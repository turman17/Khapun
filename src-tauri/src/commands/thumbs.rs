//! OS-provided thumbnails for `File` entries: videos, PDFs, documents, and
//! image files the `image` crate cannot decode (HEIC, RAW). Generation runs
//! on a single worker thread, one file at a time, so pasting many files at
//! once does not spawn a thumbnailer process per file and never blocks the
//! clipboard watcher.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use crate::media::MediaStore;

/// Longest side of a generated thumbnail, in pixels.
const MAX_PX: u32 = 512;
/// How long [`thumbnail_png`] waits for the OS thumbnailer before giving up.
#[cfg(target_os = "macos")]
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum ThumbError {
    /// Only ever returned on Linux (see `thumbnail_png`); dead code from the
    /// perspective of a macOS or Windows build.
    #[allow(dead_code)]
    #[error("thumbnails are not available on this platform")]
    Unsupported,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    #[error("thumbnail generation timed out")]
    Timeout,
    #[error("thumbnail generation failed: {0}")]
    Io(#[from] std::io::Error),
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    #[error("no thumbnail was produced")]
    NoThumbnail,
    #[error("could not decode the generated thumbnail")]
    Decode,
    #[error("could not save the thumbnail: {0}")]
    Media(#[from] crate::media::MediaError),
}

/// A thumbnail saved to the media directory, ready for `Store::set_thumbnail`.
pub struct GeneratedThumb {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
}

/// Ask the OS for a thumbnail of `path`, no larger than `max_px` on its
/// longest side, as PNG bytes.
#[cfg(target_os = "macos")]
pub fn thumbnail_png(path: &Path, max_px: u32) -> Result<Vec<u8>, ThumbError> {
    use std::process::{Command, Stdio};

    let dir = std::env::temp_dir().join(format!("khapun-thumb-{}", rand::random::<u64>()));
    std::fs::create_dir_all(&dir)?;
    let result = (|| -> Result<Vec<u8>, ThumbError> {
        let child = Command::new("qlmanage")
            .arg("-t")
            .arg("-s")
            .arg(max_px.to_string())
            .arg("-o")
            .arg(&dir)
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        wait_with_timeout(child, TIMEOUT)?;
        let png = std::fs::read_dir(&dir)?
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|ext| ext == "png"))
            .ok_or(ThumbError::NoThumbnail)?;
        Ok(std::fs::read(png)?)
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result
}

/// Poll a spawned child until it exits or `timeout` passes (killing it then):
/// `std::process::Child` has no built-in wait-with-timeout.
#[cfg(target_os = "macos")]
fn wait_with_timeout(
    mut child: std::process::Child,
    timeout: std::time::Duration,
) -> Result<(), ThumbError> {
    let start = std::time::Instant::now();
    loop {
        if child.try_wait()?.is_some() {
            return Ok(());
        }
        if start.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ThumbError::Timeout);
        }
        thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Ask the OS for a thumbnail of `path` via `IShellItemImageFactory`
/// (`SIIGBF_BIGGERSIZEOK` so a smaller cached icon is not stretched up),
/// converting the returned HBITMAP to RGBA and encoding it as PNG.
#[cfg(target_os = "windows")]
pub fn thumbnail_png(path: &Path, max_px: u32) -> Result<Vec<u8>, ThumbError> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{DeleteObject, HBITMAP};
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK,
    };

    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let bitmap: Result<HBITMAP, ThumbError> = (|| {
            let name = HSTRING::from(path.as_os_str());
            let factory: IShellItemImageFactory =
                SHCreateItemFromParsingName(&name, None).map_err(|_| ThumbError::NoThumbnail)?;
            let size = SIZE {
                cx: max_px as i32,
                cy: max_px as i32,
            };
            factory
                .GetImage(size, SIIGBF_BIGGERSIZEOK)
                .map_err(|_| ThumbError::NoThumbnail)
        })();
        let result = bitmap.and_then(|bitmap| {
            let png = bitmap_to_png(bitmap);
            let _ = DeleteObject(bitmap.into());
            png
        });
        if com.is_ok() {
            CoUninitialize();
        }
        result
    }
}

/// Read a 32-bit top-down DIB out of `bitmap` and encode it as PNG, through
/// the same encoder an image entry's own PNG uses.
#[cfg(target_os = "windows")]
unsafe fn bitmap_to_png(
    bitmap: windows::Win32::Graphics::Gdi::HBITMAP,
) -> Result<Vec<u8>, ThumbError> {
    use windows::Win32::Graphics::Gdi::{
        GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
        DIB_RGB_COLORS,
    };

    let mut info = BITMAP::default();
    let written = GetObjectW(
        bitmap.into(),
        std::mem::size_of::<BITMAP>() as i32,
        Some(std::ptr::addr_of_mut!(info).cast()),
    );
    if written == 0 {
        return Err(ThumbError::NoThumbnail);
    }
    let width = info.bmWidth;
    let height = info.bmHeight.abs();

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Negative height: a top-down DIB, so rows come out top to bottom.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0, // BI_RGB
            ..Default::default()
        },
        ..Default::default()
    };
    let mut buffer = vec![0u8; (width as usize) * (height as usize) * 4];
    let dc = GetDC(None);
    let lines = GetDIBits(
        dc,
        bitmap,
        0,
        height as u32,
        Some(buffer.as_mut_ptr().cast()),
        &mut bmi,
        DIB_RGB_COLORS,
    );
    ReleaseDC(None, dc);
    if lines == 0 {
        return Err(ThumbError::NoThumbnail);
    }
    // The DIB comes back BGRA; PNG wants RGBA.
    for pixel in buffer.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    crate::media::encode_png_bytes(&buffer, width as u32, height as u32).map_err(ThumbError::Media)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn thumbnail_png(_path: &Path, _max_px: u32) -> Result<Vec<u8>, ThumbError> {
    Err(ThumbError::Unsupported)
}

/// Generate a thumbnail for `path` and save it under `media_dir` as a plain
/// PNG, through `media.rs` (same encoding, same encryption rules as an image
/// entry's own file).
fn generate(path: &Path, media_dir: &Path) -> Result<GeneratedThumb, ThumbError> {
    use image::GenericImageView;

    let png = thumbnail_png(path, MAX_PX)?;
    let decoded = image::load_from_memory(&png).map_err(|_| ThumbError::Decode)?;
    let (width, height) = decoded.dimensions();
    let media = MediaStore::new(media_dir)?;
    let (saved_path, _) = media.save_png(&decoded.to_rgba8(), width, height)?;
    Ok(GeneratedThumb {
        path: saved_path,
        width,
        height,
    })
}

/// The single existing file a `File` entry's content names, when it names
/// exactly one (a multi-file selection has no single thumbnail to show).
pub fn single_file_path(content: &str) -> Option<PathBuf> {
    let mut lines = content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let first = lines.next()?;
    if lines.next().is_some() {
        return None;
    }
    let path = crate::classify::file_path(first)?;
    path.is_file().then_some(path)
}

struct ThumbJob {
    id: i64,
    path: PathBuf,
    media_dir: PathBuf,
    /// Re-checked right before generating, so a job that waited behind
    /// others (a backfill job, queued at low priority behind new copies)
    /// skips cleanly if the entry was deleted, or stopped qualifying as a
    /// backfill candidate, while it waited. `None` for a job enqueued by a
    /// fresh copy: it runs almost immediately, so the existing `kind`
    /// guard in `Store::set_thumbnail` is enough.
    still_pending: Option<Box<dyn Fn() -> bool + Send>>,
}

/// The worker's two inboxes: `high` (a fresh copy's own thumbnail) is
/// always drained first, so a backfill batch queued on `low` never delays
/// one.
struct Queue {
    high: Sender<ThumbJob>,
    low: Sender<ThumbJob>,
}

/// The worker thread's inboxes, started on first use.
fn queue() -> &'static Queue {
    static QUEUE: OnceLock<Queue> = OnceLock::new();
    QUEUE.get_or_init(|| {
        let (high_tx, high_rx) = mpsc::channel();
        let (low_tx, low_rx) = mpsc::channel();
        thread::Builder::new()
            .name("khapun-thumbs".into())
            .spawn(move || {
                run_queue(high_rx, low_rx, generate, |id, result| {
                    // On error the row stays a plain `File` entry; nothing to undo.
                    if let Ok(thumb) = result {
                        crate::commands::thumbnail_ready(id, thumb);
                    }
                })
            })
            .expect("failed to start the thumbnail worker thread");
        Queue {
            high: high_tx,
            low: low_tx,
        }
    })
}

/// Enqueue a thumbnail job for `id` at normal priority; starts the single
/// worker thread on first use. Jobs at the same priority run one at a
/// time, in the order they were enqueued, so pasting many files does not
/// spawn a thumbnailer process per file.
pub fn enqueue(id: i64, path: PathBuf, media_dir: PathBuf) {
    let _ = queue().high.send(ThumbJob {
        id,
        path,
        media_dir,
        still_pending: None,
    });
}

/// Enqueue a startup backfill job: runs after every already- or later-
/// queued normal copy, never ahead of one. `still_pending` is checked
/// right before generating and skips the job (without calling the OS
/// thumbnailer) when it returns `false`.
pub fn enqueue_backfill(
    id: i64,
    path: PathBuf,
    media_dir: PathBuf,
    still_pending: impl Fn() -> bool + Send + 'static,
) {
    let _ = queue().low.send(ThumbJob {
        id,
        path,
        media_dir,
        still_pending: Some(Box::new(still_pending)),
    });
}

/// Process queued jobs one at a time, always preferring `high` over `low`,
/// calling `work` to generate each thumbnail and `on_result` with the
/// outcome (skipped jobs call neither). Split out of [`queue`]'s
/// production thread so the draining order is testable without the OS
/// thumbnailer or a running app.
fn run_queue(
    high: Receiver<ThumbJob>,
    low: Receiver<ThumbJob>,
    work: impl Fn(&Path, &Path) -> Result<GeneratedThumb, ThumbError>,
    on_result: impl Fn(i64, Result<GeneratedThumb, ThumbError>),
) {
    loop {
        let job = match high.recv_timeout(Duration::from_millis(50)) {
            Ok(job) => job,
            Err(RecvTimeoutError::Timeout) => match low.try_recv() {
                Ok(job) => job,
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => continue,
            },
            Err(RecvTimeoutError::Disconnected) => match low.recv() {
                Ok(job) => job,
                Err(_) => return, // both senders are gone and drained
            },
        };
        if job
            .still_pending
            .as_ref()
            .is_some_and(|still_pending| !still_pending())
        {
            continue;
        }
        on_result(job.id, work(&job.path, &job.media_dir));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("khapun-thumbs-{name}-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn single_file_path_accepts_exactly_one_existing_path() {
        let dir = temp_dir("single");
        let file = dir.join("video.mov");
        std::fs::write(&file, b"fake").unwrap();

        assert_eq!(
            single_file_path(&file.to_string_lossy()),
            Some(file.clone())
        );
        assert_eq!(
            single_file_path(&format!("{}\n{}", file.display(), file.display())),
            None
        );
        assert_eq!(
            single_file_path(&dir.join("missing.mov").to_string_lossy()),
            None
        );
        assert_eq!(single_file_path(""), None);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn run_queue_processes_jobs_in_the_order_they_were_sent() {
        let (high_tx, high_rx) = mpsc::channel();
        let (low_tx, low_rx) = mpsc::channel();
        for id in [1, 2, 3] {
            high_tx
                .send(ThumbJob {
                    id,
                    path: PathBuf::new(),
                    media_dir: PathBuf::new(),
                    still_pending: None,
                })
                .unwrap();
        }
        drop(high_tx);
        drop(low_tx);

        let order = std::sync::Mutex::new(Vec::new());
        run_queue(
            high_rx,
            low_rx,
            |_, _| Err(ThumbError::Unsupported),
            |id, _result| order.lock().unwrap().push(id),
        );
        assert_eq!(*order.lock().unwrap(), [1, 2, 3]);
    }

    #[test]
    fn run_queue_prefers_high_priority_jobs_over_low_priority_ones() {
        let (high_tx, high_rx) = mpsc::channel();
        let (low_tx, low_rx) = mpsc::channel();
        // Sent first, but low priority: should still land after the high
        // priority job in the processing order.
        low_tx
            .send(ThumbJob {
                id: 100,
                path: PathBuf::new(),
                media_dir: PathBuf::new(),
                still_pending: None,
            })
            .unwrap();
        high_tx
            .send(ThumbJob {
                id: 1,
                path: PathBuf::new(),
                media_dir: PathBuf::new(),
                still_pending: None,
            })
            .unwrap();
        drop(high_tx);
        drop(low_tx);

        let order = std::sync::Mutex::new(Vec::new());
        run_queue(
            high_rx,
            low_rx,
            |_, _| Err(ThumbError::Unsupported),
            |id, _result| order.lock().unwrap().push(id),
        );
        assert_eq!(*order.lock().unwrap(), [1, 100]);
    }

    #[test]
    fn run_queue_skips_a_job_whose_entry_was_deleted_meanwhile() {
        let (high_tx, high_rx) = mpsc::channel();
        let (low_tx, low_rx) = mpsc::channel();
        low_tx
            .send(ThumbJob {
                id: 1,
                path: PathBuf::new(),
                media_dir: PathBuf::new(),
                // The entry was deleted while this job waited in the queue.
                still_pending: Some(Box::new(|| false)),
            })
            .unwrap();
        low_tx
            .send(ThumbJob {
                id: 2,
                path: PathBuf::new(),
                media_dir: PathBuf::new(),
                still_pending: Some(Box::new(|| true)),
            })
            .unwrap();
        drop(high_tx);
        drop(low_tx);

        let generated = std::sync::Mutex::new(Vec::new());
        let results = std::sync::Mutex::new(Vec::new());
        run_queue(
            high_rx,
            low_rx,
            |_, _| {
                generated.lock().unwrap().push(());
                Err(ThumbError::Unsupported)
            },
            |id, _result| results.lock().unwrap().push(id),
        );
        // Only the still-pending job reaches the OS thumbnailer and reports a result.
        assert_eq!(generated.lock().unwrap().len(), 1);
        assert_eq!(*results.lock().unwrap(), [2]);
    }

    #[test]
    fn generate_fails_gracefully_for_a_file_that_does_not_exist() {
        let dir = temp_dir("missing");
        let path = dir.join("missing.mp4");
        assert!(generate(&path, &dir).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "macos")]
    fn write_test_pdf(dir: &Path) -> PathBuf {
        let txt = dir.join("source.txt");
        std::fs::write(&txt, "Khapun thumbnail test\n").unwrap();
        let pdf = dir.join("sample.pdf");
        // `cupsfilter` (part of macOS) renders plain text to PDF on stdout.
        let output = std::process::Command::new("cupsfilter")
            .arg(&txt)
            .output()
            .expect("cupsfilter is part of macOS");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        std::fs::write(&pdf, &output.stdout).unwrap();
        pdf
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn thumbnail_png_generates_a_png_for_a_real_pdf() {
        let dir = temp_dir("pdf");
        let pdf = write_test_pdf(&dir);

        let png = thumbnail_png(&pdf, 128).unwrap();
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn thumbnail_png_fails_for_a_file_that_does_not_exist() {
        let dir = temp_dir("pdf-missing");
        assert!(thumbnail_png(&dir.join("missing.pdf"), 128).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn generate_saves_a_real_pdf_thumbnail_through_media_rs() {
        let base = temp_dir("generate");
        let media_dir = base.join("media");
        std::fs::create_dir_all(&media_dir).unwrap();
        let pdf = write_test_pdf(&base);

        let thumb = generate(&pdf, &media_dir).unwrap();
        assert!(thumb.width > 0 && thumb.height > 0);
        assert!(thumb.path.starts_with(&media_dir));
        assert!(crate::media::read_png(&thumb.path).is_ok());

        std::fs::remove_dir_all(&base).unwrap();
    }
}
