use super::*;
use std::{
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
    thread,
};
use windows::{Win32::UI::WindowsAndMessaging::*, core::w};

pub static READS: AtomicUsize = AtomicUsize::new(0);
pub static GPU: AtomicUsize = AtomicUsize::new(0);
pub static LOOPS: AtomicUsize = AtomicUsize::new(0);
static FIRST: AtomicUsize = AtomicUsize::new(0);
static A: AtomicUsize = AtomicUsize::new(0);
static B: AtomicUsize = AtomicUsize::new(0);
static TIMES: std::sync::Mutex<Vec<(Instant, usize)>> = std::sync::Mutex::new(Vec::new());
pub fn presented(id: isize) {
    (if id as usize == FIRST.load(Relaxed) {
        TIMES
            .lock()
            .unwrap()
            .push((Instant::now(), LOOPS.load(Relaxed)));
        &A
    } else {
        &B
    })
    .fetch_add(1, Relaxed);
}
fn pump(ms: u64) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(ms) {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
        thread::sleep(Duration::from_millis(2));
    }
}
#[test]
#[ignore = "requires BREEZE_VIDEO and an interactive Windows session"]
fn playback() -> Result<()> {
    let path = PathBuf::from(std::env::var_os("BREEZE_VIDEO").unwrap());
    let window = |width| unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("Breeze test"),
            WS_POPUP | WS_VISIBLE,
            if width == 320 { -24000 } else { -23680 },
            -24000,
            width,
            240,
            None,
            None,
            None,
            None,
        )
    };
    let (one, two) = (window(320)?, window(480)?);
    let (a, b) = (one.0 as isize, two.0 as isize);
    FIRST.store(a as usize, Relaxed);
    let (tx, rx) = std::sync::mpsc::channel();
    memory("windows");
    let fps = std::env::var("BREEZE_FPS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(60);
    let fit = std::env::var("BREEZE_FIT").unwrap_or_else(|_| "fill".to_owned());
    let span = std::env::var_os("BREEZE_SPAN").is_some();
    let worker = thread::spawn(move || run_configured(path, rx, fps, &fit, span));
    tx.send(vec![(a, true), (b, true)])?;
    for _ in 0..100 {
        pump(50);
        if A.load(Relaxed) > 15 || worker.is_finished() {
            break;
        }
    }
    if worker.is_finished() {
        return worker
            .join()
            .unwrap()
            .and_then(|_| anyhow::bail!("early exit"));
    }
    let steady = A.load(Relaxed);
    pump(2000);
    memory("two screens");
    {
        let times = TIMES.lock().unwrap();
        let times = &times[steady..];
        ensure!(times.len() > 1);
        eprintln!(
            "dual fps {:.3}",
            (times.len() - 1) as f64 / (times.last().unwrap().0 - times[0].0).as_secs_f64()
        );
    }
    assert!(B.load(Relaxed) > 0);
    tx.send(vec![(a, false), (b, false)])?;
    pump(100);
    let frozen = (READS.load(Relaxed), A.load(Relaxed), B.load(Relaxed));
    pump(400);
    assert_eq!(
        frozen,
        (READS.load(Relaxed), A.load(Relaxed), B.load(Relaxed))
    );
    let short = Instant::now();
    tx.send(vec![(a, true), (b, true)])?;
    pump(300);
    assert!(B.load(Relaxed) > frozen.2 && A.load(Relaxed) > frozen.1);
    eprintln!(
        "short resume {:?}",
        TIMES.lock().unwrap()[frozen.1].0 - short
    );
    tx.send(vec![(a, false), (b, true)])?;
    pump(100);
    let before = (A.load(Relaxed), B.load(Relaxed));
    pump(300);
    assert_eq!(before.0, A.load(Relaxed));
    assert!(before.1 < B.load(Relaxed));
    eprintln!(
        "single visible 300ms: A +0 B +{}",
        B.load(Relaxed) - before.1
    );
    tx.send(vec![(a, false), (b, false)])?;
    pump(100);
    let n = READS.load(Relaxed);
    let counts = (A.load(Relaxed), B.load(Relaxed));
    pump(6000);
    memory("paused");
    assert_eq!(n, READS.load(Relaxed));
    assert_eq!(counts, (A.load(Relaxed), B.load(Relaxed)));
    eprintln!("paused 6s: reads {n}, presents {counts:?} unchanged");
    if std::env::var_os("BREEZE_CYCLES").is_some() {
        for _ in 0..3 {
            let before = A.load(Relaxed);
            let start = Instant::now();
            tx.send(vec![(a, true)])?;
            pump(1100);
            memory("active");
            assert!(A.load(Relaxed) > before);
            eprintln!("first frame {:?}", TIMES.lock().unwrap()[before].0 - start);
            tx.send(vec![(a, false)])?;
            pump(100);
            let reads = READS.load(Relaxed);
            for _ in 0..5 {
                pump(1100);
                tx.send(vec![(a, false)])?;
            }
            assert_eq!(reads, READS.load(Relaxed));
            memory("idle cycle");
        }
    }
    let resume = Instant::now();
    tx.send(vec![(a, true)])?;
    pump(1200);
    memory("resumed single");
    let timeout = Instant::now() + Duration::from_secs(35);
    while LOOPS.load(Relaxed) == 0 && !worker.is_finished() && Instant::now() < timeout {
        pump(50);
    }
    memory("loop");
    let at_loop = A.load(Relaxed);
    pump(500);
    let start = Instant::now();
    let _ = tx.send(vec![]);
    while !worker.is_finished() && start.elapsed() < Duration::from_secs(3) {
        pump(5)
    }
    assert!(worker.is_finished());
    worker.join().unwrap()?;
    memory("released");
    unsafe {
        DestroyWindow(one)?;
        DestroyWindow(two)?;
    }
    eprintln!(
        "reads {} GPU {} loops {} presents {} / {} shutdown {:?}",
        READS.load(Relaxed),
        GPU.load(Relaxed),
        LOOPS.load(Relaxed),
        A.load(Relaxed),
        B.load(Relaxed),
        start.elapsed()
    );
    assert!(LOOPS.load(Relaxed) > 0);
    assert!(A.load(Relaxed) > at_loop);
    if std::env::var_os("BREEZE_TEST_CPU").is_some() {
        assert_eq!(GPU.load(Relaxed), 0);
    } else {
        assert!(GPU.load(Relaxed) > 0);
    }
    let times = TIMES.lock().unwrap();
    let frames = &times[times.partition_point(|t| t.0 < resume)..];
    let split = frames.partition_point(|t| t.1 == 0);
    ensure!(split >= 2 && split < frames.len());
    let mut intervals: Vec<_> = frames[..split]
        .windows(2)
        .map(|w| w[1].0 - w[0].0)
        .collect();
    let span = frames[split - 1].0 - frames[0].0;
    assert!(intervals.len() as f64 / span.as_secs_f64() <= fps as f64 + 0.5);
    intervals.sort_unstable();
    eprintln!(
        "resume {:?}, first 1s {}, {} intervals in {:?}, {:.3} fps, min/p50/p95/max {:?}/{:?}/{:?}/{:?}, loop gap {:?}, after loop {}",
        frames[0].0 - resume,
        frames.partition_point(|t| t.0 - resume < Duration::from_secs(1)),
        intervals.len(),
        span,
        intervals.len() as f64 / span.as_secs_f64(),
        intervals[0],
        intervals[intervals.len() / 2],
        intervals[intervals.len() * 95 / 100],
        intervals.last().unwrap(),
        frames[split].0 - frames[split - 1].0,
        frames.len() - split
    );
    Ok(())
}
pub unsafe fn verify_pixels(
    gpu: &Gpu,
    back: &ID3D11Texture2D,
    source: &ID3D11Texture2D,
    id: isize,
    view: &Layout,
) -> Result<()> {
    unsafe {
        let mut stage = None;
        gpu.device.CreateTexture2D(
            &D3D11_TEXTURE2D_DESC {
                Width: 64,
                Height: 64,
                ArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..Default::default()
            },
            None,
            Some(&mut stage),
        )?;
        let stage = stage.unwrap();

        let sample = |texture: &ID3D11Texture2D, left: u32, top: u32| -> Result<Vec<u8>> {
            let region = D3D11_BOX {
                left,
                right: left + 64,
                top,
                bottom: top + 64,
                front: 0,
                back: 1,
            };
            gpu.context
                .CopySubresourceRegion(&stage, 0, 0, 0, 0, texture, 0, Some(&region));
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.context
                .Map(&stage, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let mut pixels = Vec::with_capacity(64 * 256);
            for y in 0..64 {
                let row = mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize);
                pixels.extend_from_slice(std::slice::from_raw_parts(row, 256));
            }
            gpu.context.Unmap(&stage, 0);
            Ok(pixels)
        };
        let src = &view.src;
        let (x, y) = view.offset;
        let (w, h) = (src.right - src.left, src.bottom - src.top);
        ensure!(w >= 64 && h >= 64);
        let mid = h / 2 - 32;
        let pixels = sample(back, x + w / 2 - 32, y + mid)?;
        ensure!(
            pixels
                .chunks_exact(4)
                .any(|p| p[..3].iter().any(|&v| v > 8)),
            "black frame {}",
            READS.load(Relaxed)
        );
        let first = id as usize == FIRST.load(Relaxed);
        if (if first { &A } else { &B }).load(Relaxed) == 0 {
            let edge = if first { w - 64 } else { 0 };
            assert_eq!(
                sample(back, x + edge, y + mid)?,
                sample(source, src.left + edge, src.top + mid)?
            );
            if view.dims != (w, h) {
                let corner = if x > 0 || y > 0 {
                    (0, 0)
                } else {
                    (view.dims.0 - 64, view.dims.1 - 64)
                };
                ensure!(
                    sample(back, corner.0, corner.1)?
                        .chunks_exact(4)
                        .all(|p| p[..3] == [0; 3])
                );
            }
            eprintln!(
                "verified source x {}..{} y {}..{} offset {x}/{y}",
                src.left, src.right, src.top, src.bottom
            );
        }
        Ok(())
    }
}
#[test]
fn fill_crop_is_centered() {
    let crop = |size, right, bottom| {
        let r = RECT {
            left: 0,
            top: 0,
            right,
            bottom,
        };
        layout(size, r, r, Fit::Fill).src
    };
    let src = crop((1920, 1080), 1200, 1200);
    assert_eq!(
        (src.left, src.top, src.right, src.bottom),
        (420, 0, 1500, 1080)
    );
    let src = crop((1920, 1080), 1920, 800);
    assert_eq!(
        (src.left, src.top, src.right, src.bottom),
        (0, 140, 1920, 940)
    );
}

#[test]
fn disconnect_cancels_pause_and_timer() {
    for visible in [true, false] {
        let (tx, rx) = std::sync::mpsc::channel();
        drop(tx);
        let mut due = Instant::now() + Duration::from_secs(30);
        assert!(!wait_visible(
            &rx,
            &mut vec![(1, visible)],
            &mut HashMap::new(),
            &mut due
        ));
    }
}

pub fn memory(stage: &str) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn K32GetProcessMemoryInfo(process: isize, info: *mut u8, size: u32) -> i32;
    }
    // PROCESS_MEMORY_COUNTERS_EX on the x64 target.
    let mut counters = [0usize; 10];
    let size = std::mem::size_of_val(&counters) as u32;
    unsafe {
        assert_ne!(
            K32GetProcessMemoryInfo(-1, counters.as_mut_ptr().cast(), size),
            0
        );
    }
    eprintln!("{stage}: {:.1} MiB", counters[9] as f64 / 1048576.);
}

#[test]
fn output_rates() {
    for fps in [24, 30, 60] {
        let mut c = Cadence::new(fps);
        let mut frames = 0;
        for n in 0..600 {
            let timestamp = |i: i64| i * TICKS / 60;
            let delta = if n == 0 {
                0
            } else {
                timestamp(n) - timestamp(n - 1)
            };
            if c.advance(delta, timestamp(n + 1) - timestamp(n)).is_some() {
                frames += 1
            }
        }
        assert_eq!(frames, 10 * fps);
    }
}

#[test]
fn adjacent_windows_share_the_same_source_edge() {
    let a = RECT {
        left: -320,
        right: 0,
        top: -240,
        bottom: 0,
    };
    let b = RECT {
        left: 0,
        right: 480,
        top: -240,
        bottom: 0,
    };
    let canvas = union(a, b);
    for fit in [Fit::Fill, Fit::Fit, Fit::Stretch] {
        let left = layout((1920, 1080), canvas, a, fit);
        let right = layout((1920, 1080), canvas, b, fit);
        assert_eq!(left.src.right, right.src.left);
        assert_eq!(left.src.left, 0);
        assert_eq!(right.src.right, 1920);
        assert_eq!(left.src.top, right.src.top);
        assert_eq!(left.src.bottom, right.src.bottom);
        match fit {
            Fit::Fill => assert_eq!((left.src.top, left.src.bottom), (252, 828)),
            Fit::Fit => assert_eq!((left.offset.0, left.dims.0), (840, 1440)),
            Fit::Stretch => assert_eq!((left.src.right, left.dims.1), (768, 1080)),
        }
    }
}
