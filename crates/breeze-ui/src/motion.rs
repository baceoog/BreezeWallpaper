use super::{Arc, Context, Library, PathBuf, RenderImage, Task};
use image::{Frame, RgbaImage};
use std::{
    path::Path,
    sync::{
        Mutex,
        mpsc::{
            Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError, channel, sync_channel,
        },
    },
    time::Duration,
};
use windows::{
    Win32::{Media::MediaFoundation::*, System::Com::*},
    core::HSTRING,
};

type Picture = Arc<RenderImage>;
#[derive(Default)]
pub(super) struct Motion {
    pub path: Option<PathBuf>,
    pub frame: Option<Picture>,
    task: Option<Task<()>>,
    cancel: Option<Sender<()>>,
}

impl Library {
    pub(super) fn stop_motion(&mut self, cx: &mut Context<Self>) {
        // Disconnect the worker even if the GPUI task has not yet been dropped.
        self.motion.cancel.take();
        if let Some(frame) = self.motion.frame.take() {
            cx.drop_image(frame, None);
        }
        self.motion = Motion::default();
        cx.notify();
    }
    pub(super) fn hover_card(&mut self, path: &Path, over: bool, cx: &mut Context<Self>) {
        if !over {
            if self.motion.path.as_deref() == Some(path) {
                self.stop_motion(cx);
            }
            return;
        }
        self.stop_motion(cx);
        if breeze_common::is_image(path) {
            return;
        }
        let path = path.to_owned();
        self.motion.path = Some(path.clone());
        let (cancel, cancelled) = channel();
        self.motion.cancel = Some(cancel);
        let executor = cx.background_executor().clone();
        self.motion.task = Some(cx.spawn(async move |this, cx| {
            executor.timer(Duration::from_millis(480)).await;
            let (tx, rx) = sync_channel(1);
            if std::thread::Builder::new()
                .name("breeze-preview".into())
                .spawn(move || {
                    let _ = play(&path, tx, cancelled);
                })
                .is_err()
            {
                return;
            }
            loop {
                executor.timer(Duration::from_millis(40)).await;
                match rx.try_recv() {
                    Ok(frame) => {
                        if this
                            .update(cx, |ui, cx| {
                                if let Some(old) = ui.motion.frame.replace(frame) {
                                    cx.drop_image(old, None);
                                }
                                cx.notify();
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(TryRecvError::Empty) => (),
                    Err(TryRecvError::Disconnected) => {
                        let _ = this.update(cx, |ui, cx| {
                            if let Some(old) = ui.motion.frame.take() {
                                cx.drop_image(old, None);
                                cx.notify();
                            }
                        });
                        break;
                    }
                }
            }
        }));
    }
}

fn play(path: &Path, tx: SyncSender<Picture>, cancelled: Receiver<()>) -> anyhow::Result<()> {
    // Serialise decoders even when a previous read is still completing.
    static DECODER: Mutex<()> = Mutex::new(());
    let _guard = DECODER.lock().unwrap_or_else(|e| e.into_inner());
    if cancelled.try_recv() != Err(TryRecvError::Empty) {
        return Ok(());
    }
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let result = match MFStartup(MF_VERSION, MFSTARTUP_FULL) {
            Ok(()) => {
                let result = decode(path, tx, cancelled);
                let _ = MFShutdown();
                result
            }
            Err(e) => Err(e.into()),
        };
        CoUninitialize();
        result
    }
}

fn decode(path: &Path, tx: SyncSender<Picture>, cancelled: Receiver<()>) -> anyhow::Result<()> {
    const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    unsafe {
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 1)?;
        let attrs = attrs.unwrap();
        attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), &attrs)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(VIDEO, true)?;
        let ty = MFCreateMediaType()?;
        ty.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        ty.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        reader.SetCurrentMediaType(VIDEO, None, &ty)?;
        let mut next = i64::MIN;
        while cancelled.try_recv() == Err(TryRecvError::Empty) {
            let (mut flags, mut pts, mut sample) = (0, 0, None);
            reader.ReadSample(
                VIDEO,
                0,
                None,
                Some(&mut flags),
                Some(&mut pts),
                Some(&mut sample),
            )?;
            anyhow::ensure!(
                flags & MF_SOURCE_READERF_ERROR.0 as u32 == 0,
                "preview decode failed"
            );
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                next = i64::MIN;
                #[cfg(test)]
                eprintln!("MF video format changed at {pts}");
            }
            let Some(sample) = sample else { continue };
            if pts < next {
                continue;
            }
            next = pts.saturating_add(800_000);
            // The first decoded frame can renegotiate size and stride.
            let format = reader.GetCurrentMediaType(VIDEO)?;
            anyhow::ensure!(
                format.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_RGB32,
                "unexpected preview format"
            );
            let size = format.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (w, h) = ((size >> 32) as usize, size as u32 as usize);
            anyhow::ensure!(
                (1..=16384).contains(&w) && (1..=16384).contains(&h),
                "invalid dimensions"
            );
            let stride = format
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .unwrap_or((w * 4) as u32) as i32;
            let pitch = stride.unsigned_abs() as usize;
            anyhow::ensure!(pitch >= w * 4, "invalid stride");
            let scale = (w.max(h) as f32 / 480.).max(1.);
            let (dw, dh) = (
                ((w as f32 / scale) as usize).max(1),
                ((h as f32 / scale) as usize).max(1),
            );
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut len) = (std::ptr::null_mut(), 0);
            let mut pixels = vec![255u8; dw * dh * 4];
            buffer.Lock(&mut data, None, Some(&mut len))?;
            let valid = !data.is_null() && len as usize >= pitch * h;
            if valid {
                let src = std::slice::from_raw_parts(data, len as usize);
                for y in 0..dh {
                    let sy = y * h / dh;
                    let offset = if stride < 0 { h - 1 - sy } else { sy } * pitch;
                    for x in 0..dw {
                        let start = offset + x * w / dw * 4;
                        let dest = (y * dw + x) * 4;
                        pixels[dest..dest + 3].copy_from_slice(&src[start..start + 3]);
                    }
                }
            }
            buffer.Unlock()?;
            anyhow::ensure!(valid, "short video frame");
            let image = RgbaImage::from_raw(dw as u32, dh as u32, pixels).unwrap();
            if tx
                .send(Arc::new(RenderImage::new([Frame::new(image)])))
                .is_err()
            {
                break;
            }
            if cancelled.recv_timeout(Duration::from_millis(80)) != Err(RecvTimeoutError::Timeout) {
                break;
            }
        }
        Ok(())
    }
}

#[test]
#[ignore = "Requires BREEZE_UI_TEST_MP4"]
fn video_frames_and_cancellation() {
    let path = PathBuf::from(std::env::var_os("BREEZE_UI_TEST_MP4").unwrap());
    let (tx, rx) = sync_channel(1);
    let (cancel, cancelled) = channel();
    let worker = std::thread::spawn(move || play(&path, tx, cancelled));
    let mut last = rx.recv_timeout(Duration::from_secs(8)).unwrap();
    for _ in 0..5 {
        let next = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_ne!(last.as_bytes(0), next.as_bytes(0));
        last = next;
    }
    drop(cancel);
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(2)),
        Err(RecvTimeoutError::Disconnected)
    ));
    worker.join().unwrap().unwrap();
}
