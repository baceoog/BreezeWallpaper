mod video;
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashMap,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::{
            Direct3D::*,
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
        Media::MediaFoundation::*,
        System::Com::{StructuredStorage::PROPVARIANT, *},
        UI::WindowsAndMessaging::GetWindowRect,
    },
    core::{Interface, PCWSTR},
};

type Targets = Vec<(isize, bool)>;
const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

struct Runtime;
impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

pub fn run(path: PathBuf, targets: Receiver<Vec<(isize, bool)>>) -> Result<()> {
    run_configured(path, targets, 60, "fill", false)
}

#[derive(Clone, Copy)]
struct Config {
    fps: u32,
    fit: Fit,
    span: bool,
}

pub fn run_configured(
    path: PathBuf,
    targets: Receiver<Vec<(isize, bool)>>,
    fps: u32,
    fit: &str,
    span: bool,
) -> Result<()> {
    run_notified(path, targets, fps, fit, span, || {})
}
pub fn run_notified(
    path: PathBuf,
    targets: Receiver<Targets>,
    fps: u32,
    fit: &str,
    span: bool,
    ready: impl FnOnce(),
) -> Result<()> {
    let mut ready = Some(ready);
    let config = Config {
        fps: match fps {
            24 | 30 => fps,
            _ => 60,
        },
        fit: match fit {
            "fit" => Fit::Fit,
            "stretch" => Fit::Stretch,
            _ => Fit::Fill,
        },
        span,
    };
    let mut runtime = None;
    let mut position = 0;
    while let Ok(mut current) = targets.recv() {
        if current.is_empty() {
            break;
        }
        if !current.iter().any(|t| t.1) {
            continue;
        }
        unsafe {
            if runtime.is_none() {
                CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
                if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                    CoUninitialize();
                    return Err(e.into());
                }
                runtime = Some(Runtime);
            }
            #[cfg(test)]
            tests::memory("MF");
            let gpu =
                Gpu::new(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| Gpu::new(D3D_DRIVER_TYPE_WARP))?;
            #[cfg(test)]
            tests::memory("D3D");
            play(
                &path,
                &gpu,
                &targets,
                &mut current,
                config,
                &mut position,
                &mut ready,
            )?;
        }
        if current.is_empty() {
            break;
        }
        #[cfg(test)]
        tests::memory("idle");
    }
    Ok(())
}

struct Gpu {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    factory: IDXGIFactory2,
}
impl Drop for Gpu {
    fn drop(&mut self) {
        unsafe {
            self.context.ClearState();
            self.context.Flush();
            if let Ok(dxgi) = self.device.cast::<IDXGIDevice3>() {
                dxgi.Trim();
            }
        }
    }
}
impl Gpu {
    unsafe fn new(driver: D3D_DRIVER_TYPE) -> Result<Self> {
        unsafe {
            let (mut device, mut context) = (None, None);
            D3D11CreateDevice(
                None,
                driver,
                Default::default(),
                if driver == D3D_DRIVER_TYPE_HARDWARE {
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT
                } else {
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT
                },
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = device.unwrap();
            let _ = device
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
            let factory = device.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()?;
            Ok(Self {
                device,
                context: context.unwrap(),
                factory,
            })
        }
    }
}

struct Decoder {
    reader: IMFSourceReader,
    manager: Option<IMFDXGIDeviceManager>,
    converter: Option<video::Converter>,
    size: (u32, u32),
}
impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.reader.Flush(VIDEO);
            let _ = self
                .reader
                .SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
        }
    }
}
impl Decoder {
    unsafe fn open(path: &Path, gpu: Option<&Gpu>) -> Result<Self> {
        unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 4)?;
            let attrs = attrs.unwrap();
            attrs.SetUINT32(&MF_LOW_LATENCY, 1)?;
            let mut manager = None;
            if let Some(gpu) = gpu {
                let mut token = 0;
                MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
                let dxgi = manager.as_ref().unwrap();
                dxgi.ResetDevice(&gpu.device, token)?;
                attrs.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, dxgi)?;
                attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            } else {
                attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
            }
            let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
            let reader = MFCreateSourceReaderFromURL(PCWSTR(name.as_ptr()), &attrs)?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(VIDEO, true)?;
            let ty = MFCreateMediaType()?;
            ty.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            ty.SetGUID(
                &MF_MT_SUBTYPE,
                if gpu.is_some() {
                    &MFVideoFormat_NV12
                } else {
                    &MFVideoFormat_RGB32
                },
            )?;
            reader.SetCurrentMediaType(VIDEO, None, &ty)?;
            let packed = reader
                .GetCurrentMediaType(VIDEO)?
                .GetUINT64(&MF_MT_FRAME_SIZE)?;
            let size = ((packed >> 32) as u32, packed as u32);
            ensure!(size.0 > 0 && size.1 > 0, "invalid video dimensions");
            let bt709 = reader
                .GetCurrentMediaType(VIDEO)?
                .GetUINT32(&MF_MT_YUV_MATRIX)
                .map(|v| v == MFVideoTransferMatrix_BT709.0 as u32)
                .unwrap_or(size.1 >= 720);
            let converter = gpu
                .map(|g| video::Converter::new(g, size, bt709))
                .transpose()?;
            Ok(Self {
                converter,
                reader,
                manager,
                size,
            })
        }
    }

    unsafe fn read(&self) -> Result<(u32, i64, Option<IMFSample>)> {
        unsafe {
            let (mut flags, mut pts, mut sample) = (0, 0, None);
            #[cfg(test)]
            tests::READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.reader.ReadSample(
                VIDEO,
                0,
                None,
                Some(&mut flags),
                Some(&mut pts),
                Some(&mut sample),
            )?;
            ensure!(
                flags & MF_SOURCE_READERF_ERROR.0 as u32 == 0,
                "video decode failed"
            );
            Ok((flags, pts, sample))
        }
    }
}

struct Frame {
    texture: ID3D11Texture2D,
    index: u32,
    // Keep the decoder's pool slot reserved through all copies.
    _sample: IMFSample,
}
unsafe fn frame(
    gpu: &Gpu,
    decoder: &Decoder,
    sample: IMFSample,
    upload: &mut Option<ID3D11Texture2D>,
) -> Result<Frame> {
    unsafe {
        #[cfg(test)]
        if tests::READS.load(std::sync::atomic::Ordering::Relaxed) == 1 {
            tests::memory("first sample");
        }
        let buffer = sample.GetBufferByIndex(0)?;
        if let Ok(dx) = buffer.cast::<IMFDXGIBuffer>() {
            let mut ptr = std::ptr::null_mut();
            dx.GetResource(&ID3D11Texture2D::IID, &mut ptr)?;
            let texture = ID3D11Texture2D::from_raw(ptr);
            let mut desc = Default::default();
            texture.GetDesc(&mut desc);
            ensure!(
                desc.Format == DXGI_FORMAT_NV12,
                "unexpected GPU format {:?}",
                desc.Format
            );
            #[cfg(test)]
            tests::GPU.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return Ok(Frame {
                texture: decoder
                    .converter
                    .as_ref()
                    .context("missing NV12 processor")?
                    .convert(&texture, dx.GetSubresourceIndex()?)?,
                index: 0,
                _sample: sample,
            });
        }
        ensure!(
            decoder.manager.is_none(),
            "NV12 sample without DXGI surface"
        );
        let (w, h) = decoder.size;
        if upload.is_none() {
            gpu.device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    ..Default::default()
                },
                None,
                Some(upload),
            )?;
        }
        let texture = upload.as_ref().unwrap().clone();
        let mut data = std::ptr::null_mut();
        if let Ok(surface) = buffer.cast::<IMF2DBuffer>() {
            let mut pitch = 0;
            surface.Lock2D(&mut data, &mut pitch)?;
            if pitch > 0 {
                gpu.context
                    .UpdateSubresource(&texture, 0, None, data.cast(), pitch as u32, 0);
            } else {
                for y in 0..h {
                    let row = D3D11_BOX {
                        left: 0,
                        right: w,
                        top: y,
                        bottom: y + 1,
                        front: 0,
                        back: 1,
                    };
                    gpu.context.UpdateSubresource(
                        &texture,
                        0,
                        Some(&row),
                        data.offset(y as isize * pitch as isize).cast(),
                        w * 4,
                        0,
                    );
                }
            }
            surface.Unlock2D()?;
        } else {
            let buffer = sample.ConvertToContiguousBuffer()?;
            let mut len = 0;
            buffer.Lock(&mut data, None, Some(&mut len))?;
            let valid = len as u64 >= w as u64 * h as u64 * 4;
            if valid {
                gpu.context
                    .UpdateSubresource(&texture, 0, None, data.cast(), len / h, 0);
            }
            buffer.Unlock()?;
            ensure!(valid, "short RGB frame");
        }
        Ok(Frame {
            texture,
            index: 0,
            _sample: sample,
        })
    }
}

struct Screen {
    swap: IDXGISwapChain1,
    size: (u32, u32),
}

#[derive(Clone, Copy)]
enum Fit {
    Fill,
    Fit,
    Stretch,
}

struct Layout {
    src: D3D11_BOX,
    offset: (u32, u32),
    dims: (u32, u32),
}

// Map shared screen edges once into source pixels. Negative coordinates
// represent letterbox space, not an out-of-bounds texture read.
fn layout((w, h): (u32, u32), canvas: RECT, tile: RECT, fit: Fit) -> Layout {
    let cw = (canvas.right - canvas.left) as f64;
    let ch = (canvas.bottom - canvas.top) as f64;
    let (sx, sy) = (w as f64 / cw, h as f64 / ch);
    let (sx, sy) = match fit {
        Fit::Fill => (sx.min(sy), sx.min(sy)),
        Fit::Fit => (sx.max(sy), sx.max(sy)),
        Fit::Stretch => (sx, sy),
    };
    let axis = |start: i32, end: i32, origin: i32, extent: f64, pixels: u32, scale: f64| {
        let map = |x: i32| {
            (((x - origin) as f64 - extent / 2.) * scale + pixels as f64 / 2.).round() as i64
        };
        let l = map(start);
        let r = map(end).max(l + 1);
        let a = l.clamp(0, pixels as i64);
        let b = r.clamp(0, pixels as i64);
        (a as u32, b as u32, (a - l).max(0) as u32, (r - l) as u32)
    };
    let (left, right, x, width) = axis(tile.left, tile.right, canvas.left, cw, w, sx);
    let (top, bottom, y, height) = axis(tile.top, tile.bottom, canvas.top, ch, h, sy);
    Layout {
        src: D3D11_BOX {
            left,
            right,
            top,
            bottom,
            front: 0,
            back: 1,
        },
        offset: (x, y),
        dims: (width, height),
    }
}

fn bounds(id: isize) -> Option<RECT> {
    let mut rect = RECT::default();
    unsafe {
        GetWindowRect(HWND(id as _), &mut rect).ok()?;
    }
    (rect.right > rect.left && rect.bottom > rect.top).then_some(rect)
}
fn union(a: RECT, b: RECT) -> RECT {
    RECT {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

unsafe fn draw(
    gpu: &Gpu,
    screens: &mut HashMap<isize, Screen>,
    id: isize,
    view: Layout,
    frame: &Frame,
) -> Result<()> {
    unsafe {
        let hwnd = HWND(id as _);

        let Layout {
            src,
            offset: (x, y),
            dims,
        } = view;
        // A near-zero or extreme window aspect ratio must not allocate a giant swap chain.
        if dims.0 > 16384 || dims.1 > 16384 || dims.0 as u64 * dims.1 as u64 > 33_554_432 {
            anyhow::bail!("invalid output size");
        }
        let screen = match screens.entry(id) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let desc = DXGI_SWAP_CHAIN_DESC1 {
                    Width: dims.0,
                    Height: dims.1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 2,
                    Scaling: DXGI_SCALING_STRETCH,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                    AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                    ..Default::default()
                };
                let swap =
                    gpu.factory
                        .CreateSwapChainForHwnd(&gpu.device, hwnd, &desc, None, None)?;
                e.insert(Screen { swap, size: dims })
            }
        };
        if screen.size != dims {
            screen.swap.ResizeBuffers(
                0,
                dims.0,
                dims.1,
                DXGI_FORMAT_UNKNOWN,
                DXGI_SWAP_CHAIN_FLAG(0),
            )?;
            screen.size = dims;
        }
        let back: ID3D11Texture2D = screen.swap.GetBuffer(0)?;

        if dims != (src.right - src.left, src.bottom - src.top) {
            let mut target = None;
            gpu.device
                .CreateRenderTargetView(&back, None, Some(&mut target))?;
            gpu.context
                .ClearRenderTargetView(target.as_ref().unwrap(), &[0., 0., 0., 1.]);
        }
        if src.right > src.left && src.bottom > src.top {
            gpu.context.CopySubresourceRegion(
                &back,
                0,
                x,
                y,
                0,
                &frame.texture,
                frame.index,
                Some(&src),
            );
        }
        #[cfg(test)]
        tests::verify_pixels(gpu, &back, &frame.texture, id, &view)?;
        screen.swap.Present(0, DXGI_PRESENT(0)).ok()?;
        #[cfg(test)]
        tests::presented(id);
        Ok(())
    }
}

fn wait_visible(
    rx: &Receiver<Targets>,
    targets: &mut Targets,
    screens: &mut HashMap<isize, Screen>,
    due: &mut Instant,
) -> bool {
    let mut paused_since = None;
    loop {
        let paused = !targets.iter().any(|t| t.1);
        let now = Instant::now();
        let msg = if paused {
            // Repeated snapshots while hidden must not extend the idle deadline.
            let start = *paused_since.get_or_insert(now);
            let Some(left) = Duration::from_secs(5).checked_sub(now - start) else {
                return false;
            };
            let result = rx.recv_timeout(left);
            *due += now.elapsed();
            match result {
                Err(RecvTimeoutError::Timeout) => return false,
                r => r.ok(),
            }
        } else {
            paused_since = None;
            match rx.try_recv() {
                Ok(v) => Some(v),
                Err(TryRecvError::Disconnected) => None,
                Err(TryRecvError::Empty) if *due <= now => return true,
                Err(TryRecvError::Empty) => {
                    let left = *due - now;
                    // Channel timeouts on Windows may overshoot by one timer tick.
                    if left <= Duration::from_millis(16) {
                        std::thread::sleep(left.min(Duration::from_millis(4)));
                        continue;
                    }
                    match rx.recv_timeout(left - Duration::from_millis(16)) {
                        Err(RecvTimeoutError::Timeout) => continue,
                        r => r.ok(),
                    }
                }
            }
        };
        *targets = msg.unwrap_or_default();
        if targets.is_empty() {
            return false;
        }
        screens.retain(|id, _| targets.iter().any(|t| t.0 == *id));
    }
}

const TICKS: i64 = 10_000_000;
struct Cadence {
    fps: i64,
    slot: i64,
    elapsed: i64,
    last: i64,
}
impl Cadence {
    fn new(fps: u32) -> Self {
        Self {
            fps: fps as i64,
            slot: 0,
            elapsed: 0,
            last: 0,
        }
    }
    // Select the source frame covering each output timestamp. Never duplicate
    // a slow source, and keep fractional frame periods across loop boundaries.
    fn advance(&mut self, delta: i64, duration: i64) -> Option<Duration> {
        self.elapsed += delta;
        let next = self.slot * TICKS / self.fps;
        if self.elapsed + duration <= next + 2 {
            return None;
        }
        let moment = self.elapsed.max(next);
        self.slot = (self.slot + 1).max((self.elapsed * self.fps + 2 * self.fps) / TICKS + 1);
        let delay = moment - self.last;
        self.last = moment;
        Some(Duration::from_nanos(delay as u64 * 100))
    }
}

unsafe fn play(
    path: &Path,
    gpu: &Gpu,
    rx: &Receiver<Targets>,
    targets: &mut Targets,
    config: Config,
    position: &mut i64,
    ready: &mut Option<impl FnOnce()>,
) -> Result<()> {
    unsafe {
        let mut screens = HashMap::new();
        let preferred = Some(gpu);
        #[cfg(test)]
        let preferred = preferred.filter(|_| std::env::var_os("BREEZE_TEST_CPU").is_none());
        let mut decoder = Decoder::open(path, preferred).or_else(|_| Decoder::open(path, None))?;
        #[cfg(test)]
        tests::memory("reader");
        let mut resume = (*position).max(0);
        if resume > 0 {
            decoder
                .reader
                .SetCurrentPosition(&Default::default(), &PROPVARIANT::from(resume))?;
        }
        let mut due = Instant::now();
        let mut previous = None;
        let mut upload = None;
        let mut duration = 166667;
        let mut started = false;
        let mut preroll = 0u64;
        let mut cadence = Cadence::new(config.fps);
        loop {
            if !wait_visible(rx, targets, &mut screens, &mut due) {
                return Ok(());
            }
            let result = (|| -> Result<_> {
                let (flags, pts, sample) = decoder.read()?;
                let Some(sample) = sample else {
                    if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                        ensure!(previous.is_some() || resume > 0, "empty video stream");
                        decoder
                            .reader
                            .SetCurrentPosition(&Default::default(), &PROPVARIANT::from(0i64))?;
                        previous = None;
                        resume = 0;
                        #[cfg(test)]
                        tests::LOOPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    return Ok(None);
                };
                if resume > 0 && pts < resume {
                    // A tight keyframe-to-PTS seek queues many outstanding DXVA
                    // surfaces. Pace discarded frames only, outside normal playback.
                    drop(sample);
                    if decoder.manager.is_some() {
                        preroll += 1;
                        if preroll % 2 == 0 {
                            std::thread::sleep(Duration::from_millis(3));
                        }
                    }
                    return Ok(None);
                }
                #[cfg(test)]
                if resume > 0 {
                    tests::memory("preroll");
                }
                resume = 0;
                let delta = match previous {
                    Some(last) if pts > last => pts - last,
                    _ if previous.is_some() || started => duration,
                    _ => 0,
                };
                previous = Some(pts);
                duration = sample
                    .GetSampleDuration()
                    .ok()
                    .filter(|v| *v > 0)
                    .unwrap_or(duration);
                let Some(delay) = cadence.advance(delta, duration) else {
                    return Ok(None);
                };
                Ok(Some((
                    pts,
                    delay,
                    frame(gpu, &decoder, sample, &mut upload)?,
                )))
            })();
            let (pts, delay, picture) = match result {
                Ok(Some(v)) => v,
                Ok(None) => continue,
                Err(e) if decoder.manager.is_some() && !started => {
                    #[cfg(test)]
                    eprintln!("GPU frame: {e:?}");
                    decoder = Decoder::open(path, None)
                        .with_context(|| format!("GPU decode failed: {e}"))?;
                    previous = None;
                    resume = *position;
                    cadence = Cadence::new(config.fps);
                    continue;
                }
                Err(e) => return Err(e),
            };
            if started {
                due += delay;
            } else {
                due = Instant::now();
            }
            if !wait_visible(rx, targets, &mut screens, &mut due) {
                return Ok(());
            }
            if due.elapsed() > Duration::from_millis(100) {
                due = Instant::now()
            }
            let canvas = if config.span {
                targets.iter().filter_map(|t| bounds(t.0)).reduce(union)
            } else {
                None
            };
            let mut presented = 0;
            for &(id, visible) in targets.iter() {
                if visible && let Some(tile) = bounds(id) {
                    draw(
                        gpu,
                        &mut screens,
                        id,
                        layout(decoder.size, canvas.unwrap_or(tile), tile, config.fit),
                        &picture,
                    )?;
                    presented += 1;
                }
            }
            if presented == targets.len()
                && let Some(notify) = ready.take()
            {
                notify();
            }
            if !started {
                due = Instant::now();
                #[cfg(test)]
                if *position > 0 {
                    eprintln!("requested {} presented {pts}", *position);
                    assert!((pts - *position).abs() <= duration);
                }
            }
            *position = pts;
            started = true;
        }
    }
}
#[cfg(test)]
mod tests;
