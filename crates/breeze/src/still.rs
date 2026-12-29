use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
    ptr::null,
    sync::{Arc, mpsc},
    thread,
};

use anyhow::{Result, ensure};
use breeze::Targets;
use breeze_common::{Fit, is_image};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{Shell::*, WindowsAndMessaging::*},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Area {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}
impl Area {
    fn union(self, b: Self) -> Self {
        let x = self.x.min(b.x);
        let y = self.y.min(b.y);
        Self {
            x,
            y,
            w: (self.x + self.w).max(b.x + b.w) - x,
            h: (self.y + self.h).max(b.y + b.h) - y,
        }
    }
    fn place(self, size: (i32, i32), fit: Fit) -> Self {
        if fit == Fit::Stretch {
            return self;
        }
        let (sw, sh) = size;
        let sx = self.w as f64 / sw as f64;
        let sy = self.h as f64 / sh as f64;
        let scale = if fit == Fit::Fill {
            sx.max(sy)
        } else {
            sx.min(sy)
        };
        let w = ((sw as f64 * scale).round() as i32).max(1);
        let h = ((sh as f64 * scale).round() as i32).max(1);
        Self {
            x: self.x + (self.w - w) / 2,
            y: self.y + (self.h - h) / 2,
            w,
            h,
        }
    }
}

struct Bitmap {
    size: (i32, i32),
    pixels: Vec<u8>,
}
impl Bitmap {
    fn load(path: &Path) -> Result<Self> {
        let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
        ensure!(
            matches!(
                reader.format(),
                Some(image::ImageFormat::Jpeg | image::ImageFormat::Png)
            ),
            "图片格式不匹配"
        );
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(16384);
        limits.max_image_height = Some(16384);
        limits.max_alloc = Some(256 * 1024 * 1024);
        reader.limits(limits);
        let rgba = reader.decode()?.into_rgba8();
        let size = (rgba.width() as i32, rgba.height() as i32);
        let mut pixels = rgba.into_raw();
        // BI_RGB consumes BGRX. Composite transparent PNG pixels over black once.
        for p in pixels.chunks_exact_mut(4) {
            p.swap(0, 2);
            let a = u16::from(p[3]);
            if a != 255 {
                for channel in &mut p[..3] {
                    *channel = ((u16::from(*channel) * a + 127) / 255) as u8;
                }
            }
        }
        Ok(Self { size, pixels })
    }
}

#[derive(Clone)]
struct Paint {
    bitmap: Arc<Bitmap>,
    dest: Area,
}
// The platform owns the HWND. Keep paint data on its message thread and release it on destruction.
thread_local! {static PAINTS:RefCell<BTreeMap<isize,Paint>>=const {RefCell::new(BTreeMap::new())};}
unsafe extern "system" fn paint(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        let key = hwnd as isize;
        if msg == WM_NCDESTROY {
            PAINTS.with_borrow_mut(|items| items.remove(&key));
        } else if matches!(msg, WM_PAINT | WM_PRINTCLIENT)
            && let Some(frame) = PAINTS.with_borrow(|items| items.get(&key).cloned())
        {
            let mut ps = PAINTSTRUCT::default();
            let dc = if msg == WM_PAINT {
                BeginPaint(hwnd, &mut ps)
            } else {
                GetClientRect(hwnd, &mut ps.rcPaint);
                w as HDC
            };
            if !dc.is_null() {
                let (width, height) = frame.bitmap.size;
                let d = frame.dest;
                let mut info = BITMAPINFO::default();
                info.bmiHeader = BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as _,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                };
                let filled = FillRect(dc, &ps.rcPaint, GetStockObject(BLACK_BRUSH));
                SetStretchBltMode(dc, HALFTONE);
                SetBrushOrgEx(dc, 0, 0, std::ptr::null_mut());
                let rows = StretchDIBits(
                    dc,
                    d.x,
                    d.y,
                    d.w,
                    d.h,
                    0,
                    0,
                    width,
                    height,
                    frame.bitmap.pixels.as_ptr().cast(),
                    &info,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                );
                if msg == WM_PAINT {
                    EndPaint(hwnd, &ps);
                } else {
                    return (filled != 0 && rows != 0 && rows != -1) as isize;
                }
            }
            return 0;
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}

// A hidden or occluded window has an empty visible clip. Exercise the same
// paint path on a private DC before promoting it, without sampling the desktop.
unsafe fn first_frame(hwnd: HWND) -> Result<()> {
    unsafe {
        let mut rect = RECT::default();
        ensure!(
            GetClientRect(hwnd, &mut rect) != 0 && rect.right > 0 && rect.bottom > 0,
            "图片窗口尺寸无效"
        );
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        ensure!(!dc.is_null(), "图片设备上下文创建失败");
        let bitmap = CreateBitmap(rect.right, rect.bottom, 1, 32, null());
        let old = SelectObject(dc, bitmap);
        let ok = !bitmap.is_null()
            && !old.is_null()
            && SendMessageW(hwnd, WM_PRINTCLIENT, dc as _, 0) == 1;
        if !old.is_null() {
            SelectObject(dc, old);
        }
        DeleteDC(dc);
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        ensure!(ok, "图片首帧绘制失败");
        Ok(())
    }
}

enum Decode {
    Loading(mpsc::Receiver<Result<Arc<Bitmap>>>),
    Ready(Arc<Bitmap>),
    Failed(String),
}
impl Decode {
    fn start(path: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(Bitmap::load(&path).map(Arc::new));
        });
        Self::Loading(rx)
    }
    fn get(&mut self) -> Option<&Arc<Bitmap>> {
        if let Self::Loading(rx) = self {
            *self = match rx.try_recv() {
                Ok(Ok(b)) => Self::Ready(b),
                Err(mpsc::TryRecvError::Empty) => return None,
                Ok(Err(e)) => Self::Failed(format!("{e:#}")),
                Err(_) => Self::Failed("解码线程退出".into()),
            };
        }
        match self {
            Self::Ready(b) => Some(b),
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct Stills(BTreeMap<PathBuf, Decode>);
impl Stills {
    pub fn reuse(&self) -> Self {
        Self(
            self.0
                .iter()
                .filter_map(|(path, decode)| match decode {
                    Decode::Ready(bitmap) => Some((path.clone(), Decode::Ready(bitmap.clone()))),
                    _ => None,
                })
                .collect(),
        )
    }
    pub fn sync(
        &mut self,
        groups: &mut BTreeMap<PathBuf, Targets>,
        screens: &BTreeMap<isize, (i32, i32, i32, i32)>,
        fit: Fit,
        span: bool,
    ) -> Result<bool> {
        let mut ready = true;
        self.0.retain(|path, _| groups.contains_key(path));
        let mut wanted = BTreeMap::new();
        groups.retain(|path, targets| {
            if !is_image(path) {
                return true;
            }
            let Some(bitmap) = self
                .0
                .entry(path.clone())
                .or_insert_with(|| Decode::start(path.clone()))
                .get()
            else {
                ready = false;
                return false;
            };
            let views: Vec<_> = targets
                .iter()
                .filter_map(|&(hwnd, _)| {
                    let &(x, y, w, h) = screens.get(&hwnd)?;
                    Some((hwnd, Area { x, y, w, h }))
                })
                .collect();
            let whole = views.iter().map(|v| v.1).reduce(Area::union);
            for (hwnd, view) in views {
                let canvas = if span { whole.unwrap_or(view) } else { view };
                let mut dest = canvas.place(bitmap.size, fit);
                dest.x -= view.x;
                dest.y -= view.y;
                wanted.insert(
                    hwnd,
                    Paint {
                        bitmap: bitmap.clone(),
                        dest,
                    },
                );
            }
            false
        });
        for decode in self.0.values() {
            if let Decode::Failed(reason) = decode {
                anyhow::bail!("图片解码失败 · {reason}");
            }
        }
        let old = PAINTS.with_borrow(|items| {
            items
                .keys()
                .filter(|h| screens.contains_key(h))
                .copied()
                .collect::<Vec<_>>()
        });
        for hwnd in old {
            if !wanted.contains_key(&hwnd) {
                PAINTS.with_borrow_mut(|items| items.remove(&hwnd));
                unsafe {
                    RemoveWindowSubclass(hwnd as _, Some(paint), 1);
                }
            }
        }
        for (hwnd, frame) in wanted {
            let same = PAINTS.with_borrow(|items| {
                items.get(&hwnd).is_some_and(|old| {
                    old.dest == frame.dest && Arc::ptr_eq(&old.bitmap, &frame.bitmap)
                })
            });
            if !same {
                ensure!(
                    unsafe { SetWindowSubclass(hwnd as _, Some(paint), 1, 0) } != 0,
                    "图片窗口初始化失败"
                );
                PAINTS.with_borrow_mut(|items| items.insert(hwnd, frame));
                unsafe {
                    first_frame(hwnd as _)?;
                    InvalidateRect(hwnd as _, null(), 0);
                }
            }
        }
        Ok(ready)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn png_jpeg_and_cached_repaint() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("still-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let png = dir.join("alpha.png");
        let jpg = dir.join("red.jpg");
        image::RgbaImage::from_pixel(32, 16, image::Rgba([255, 0, 0, 128]))
            .save(&png)
            .unwrap();
        image::RgbImage::from_pixel(32, 16, image::Rgb([255, 0, 0]))
            .save(&jpg)
            .unwrap();
        assert_eq!(&Bitmap::load(&png).unwrap().pixels[..3], &[0, 0, 128]);
        assert!(Bitmap::load(&jpg).unwrap().pixels[2] > 250);
        // Off-screen windows have an empty visible clip. Paint into a private memory DC instead.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                windows_sys::core::w!("STATIC"),
                null(),
                WS_POPUP,
                -24000,
                -24000,
                64,
                64,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                null(),
            );
            assert!(!hwnd.is_null());
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            let surface = CreateBitmap(64, 64, 1, 32, null());
            assert!(!dc.is_null() && !surface.is_null());
            let old = SelectObject(dc, surface);
            assert!(!old.is_null());
            let id = hwnd as isize;
            let screens = BTreeMap::from([(id, (0, 0, 64, 64))]);
            let mut cache = Stills::default();
            for path in [png, jpg] {
                let mut refresh = |fit| {
                    let mut groups = BTreeMap::from([(path.clone(), vec![(id, true)])]);
                    cache.sync(&mut groups, &screens, fit, false).unwrap();
                    assert!(groups.is_empty());
                };
                for _ in 0..200 {
                    refresh(Fit::Fit);
                    if PAINTS.with_borrow(|p| p.contains_key(&id)) {
                        break;
                    }
                    thread::sleep(std::time::Duration::from_millis(5));
                }
                let decoded = PAINTS.with_borrow(|p| p[&id].bitmap.clone());
                std::fs::remove_file(&path).unwrap();
                for fit in [Fit::Fit, Fit::Fill, Fit::Stretch, Fit::Fit] {
                    refresh(fit);
                    assert!(PAINTS.with_borrow(|p| Arc::ptr_eq(&decoded, &p[&id].bitmap)));
                    SendMessageW(hwnd, WM_PRINTCLIENT, dc as usize, 0);
                    let center = GetPixel(dc, 32, 32);
                    let edge = GetPixel(dc, 32, 1);
                    let expected = decoded.pixels[2] as u32;
                    assert_eq!(center, expected, "color {center:x}");
                    assert_eq!(edge == 0, fit == Fit::Fit);
                }
                cache
                    .sync(&mut BTreeMap::new(), &screens, Fit::Fill, false)
                    .unwrap();
                assert!(PAINTS.with_borrow(|p| p.is_empty()));
            }
            SelectObject(dc, old);
            DeleteObject(surface);
            DeleteDC(dc);
            DestroyWindow(hwnd);
        }
        std::fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn fit_modes_and_negative_span() {
        let screen = Area {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        };
        assert_eq!(
            screen.place((100, 100), Fit::Fit),
            Area {
                x: 420,
                y: 0,
                w: 1080,
                h: 1080
            }
        );
        assert_eq!(
            screen.place((100, 100), Fit::Fill),
            Area {
                x: 0,
                y: -420,
                w: 1920,
                h: 1920
            }
        );
        assert_eq!(screen.place((100, 100), Fit::Stretch), screen);
        assert_eq!(
            screen.union(Area {
                x: -1920,
                y: 61,
                ..screen
            }),
            Area {
                x: -1920,
                y: 0,
                w: 3840,
                h: 1141
            }
        );
    }
}
