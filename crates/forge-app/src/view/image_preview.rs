//! File image previews. Loading, decoding, scaling and graphics encoding are
//! owned by one latest-selection worker; the render path only paints prepared data.
use crate::outer_image_protocol::{self, OuterImageProtocol};
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{
    codecs::png::PngEncoder,
    imageops::{resize, FilterType},
    GenericImageView, ImageEncoder, ImageFormat, ImageReader, RgbaImage,
};
use ratatui::{
    buffer::{Buffer, CellDiffOption},
    layout::Rect,
    style::{Color, Style},
    widgets::Widget,
};
use ratatui_image::{picker::Picker, protocol::Protocol, Image, Resize};
use std::{
    collections::VecDeque,
    fs::{File, Metadata},
    hash::{Hash, Hasher},
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex, OnceLock,
    },
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::Notify;

const MAX_IMAGE_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PASSTHROUGH_BASE64_BYTES: usize = 512 * 1024;
const MAX_IMAGE_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_PREVIEW_CELLS: u32 = 32 * 1024;
const CACHE_ENTRIES: usize = 6;
const DEBOUNCE: Duration = Duration::from_millis(35);

#[derive(Clone, PartialEq, Eq)]
struct RequestKey {
    path: PathBuf,
    file_size: u64,
    revision: u64,
    width: u16,
    height: u16,
    protocol: OuterImageProtocol,
}

#[derive(Clone)]
struct Request {
    key: RequestKey,
    sequence: u64,
    deadline: Instant,
    notify: Arc<Notify>,
}

#[derive(Clone, PartialEq, Eq)]
struct FileVersion {
    size: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    inode: (u64, u64, i64, i64),
}
impl FileVersion {
    fn from_metadata(meta: &Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            size: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            inode: (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()),
        }
    }
}

struct Prepared {
    format_label: &'static str,
    pixel_w: u32,
    pixel_h: u32,
    file_size: u64,
    halfblocks: Protocol,
    native: Option<String>,
}

type Outcome = Result<Arc<Prepared>, &'static str>;
struct CacheEntry {
    key: RequestKey,
    version: FileVersion,
    image: Arc<Prepared>,
}
impl CacheEntry {
    fn matches(&self, key: &RequestKey, version: &FileVersion) -> bool {
        // Selection revision forces a background stat, even for the same path
        // and size; the version determines whether decoded work can be reused.
        self.key.path == key.path
            && self.version == *version
            && self.key.width == key.width
            && self.key.height == key.height
            && self.key.protocol == key.protocol
            && version.modified.is_some()
    }
}

#[derive(Default)]
struct Slot {
    sequence: u64,
    desired: Option<Request>,
    result: Option<Outcome>,
    stop: bool,
}

#[derive(Default)]
struct Shared {
    slot: Mutex<Slot>,
    wake: Condvar,
    ready: AtomicBool,
}

/// Lives with the mounted preview state, not with the process or a render.
#[derive(Default)]
pub(crate) struct ImagePreviewWorker {
    shared: OnceLock<Arc<Shared>>,
}

impl ImagePreviewWorker {
    fn request(&self, key: RequestKey, notify: Arc<Notify>) -> Option<Outcome> {
        let shared = self.shared.get_or_init(|| {
            let shared = Arc::new(Shared::default());
            let worker = shared.clone();
            if std::thread::Builder::new()
                .name("forge-image-preview".into())
                .spawn(move || worker_loop(worker))
                .is_err()
            {
                shared.slot.lock().expect("image preview slot").stop = true;
            }
            shared
        });
        let mut slot = shared.slot.lock().expect("image preview slot");
        if slot.stop {
            return Some(Err("Image preview worker unavailable"));
        }
        if slot.desired.as_ref().is_some_and(|r| r.key == key) {
            return slot.result.clone();
        }
        slot.sequence = slot.sequence.wrapping_add(1);
        slot.result = None;
        slot.desired = Some(Request {
            key,
            sequence: slot.sequence,
            deadline: Instant::now() + DEBOUNCE,
            notify,
        });
        shared.wake.notify_one();
        None
    }

    pub(crate) fn clear(&self) {
        if let Some(shared) = self.shared.get() {
            let mut slot = shared.slot.lock().expect("image preview slot");
            if slot.desired.take().is_some() {
                slot.sequence = slot.sequence.wrapping_add(1);
                slot.result = None;
                shared.wake.notify_one();
            }
        }
    }

    pub(crate) fn take_ready(&self) -> bool {
        self.shared
            .get()
            .is_some_and(|s| s.ready.swap(false, Ordering::AcqRel))
    }
}

impl Drop for ImagePreviewWorker {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.get() {
            shared.slot.lock().expect("image preview slot").stop = true;
            shared.wake.notify_one();
        }
    }
}

fn worker_loop(shared: Arc<Shared>) {
    let mut cache = VecDeque::<CacheEntry>::new();
    let mut completed = None;
    loop {
        let request = {
            let mut slot = shared.slot.lock().expect("image preview slot");
            loop {
                if slot.stop {
                    return;
                }
                if let Some(r) = slot
                    .desired
                    .as_ref()
                    .filter(|r| Some(r.sequence) != completed)
                {
                    let remaining = r.deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        break r.clone();
                    }
                    slot = shared
                        .wake
                        .wait_timeout(slot, remaining)
                        .expect("image preview wait")
                        .0;
                } else {
                    slot = shared.wake.wait(slot).expect("image preview wait");
                }
            }
        };
        // Do not hold the shared/UI lock during any filesystem or codec work.
        let fresh = || {
            let slot = shared.slot.lock().expect("image preview slot");
            !slot.stop
                && slot
                    .desired
                    .as_ref()
                    .is_some_and(|r| r.sequence == request.sequence)
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            prepare(&request.key, &mut cache, fresh)
        }))
        .unwrap_or(Err("Image decoder failed"));
        completed = Some(request.sequence);
        let mut slot = shared.slot.lock().expect("image preview slot");
        if !slot.stop
            && slot
                .desired
                .as_ref()
                .is_some_and(|r| r.sequence == request.sequence)
        {
            slot.result = Some(result);
            shared.ready.store(true, Ordering::Release);
            drop(slot);
            request.notify.notify_one();
        }
    }
}

fn prepare(
    key: &RequestKey,
    cache: &mut VecDeque<CacheEntry>,
    fresh: impl Fn() -> bool,
) -> Outcome {
    // Reject special files before opening (e.g. a FIFO with a PNG suffix).
    let path_meta = std::fs::metadata(&key.path).map_err(|_| "Unable to inspect image")?;
    if !path_meta.is_file() {
        return Err("Image is not a regular file");
    }
    let mut file = File::open(&key.path).map_err(|_| "Unable to open image")?;
    let meta = file.metadata().map_err(|_| "Unable to inspect image")?;
    let version = FileVersion::from_metadata(&meta);
    if FileVersion::from_metadata(&path_meta) != version {
        return Err("Image changed while loading");
    }
    if !meta.is_file() || version.size == 0 || version.size > MAX_IMAGE_FILE_BYTES {
        return Err("Empty image or file exceeds preview limit (16 MiB)");
    }
    if let Some(index) = cache.iter().position(|entry| entry.matches(key, &version)) {
        let entry = cache.remove(index).expect("cache position");
        let image = entry.image.clone();
        cache.push_front(entry);
        return Ok(image);
    }
    if !fresh() {
        return Err("Image selection changed");
    }

    let mut bytes = Vec::with_capacity(version.size as usize);
    (&mut file)
        .take(MAX_IMAGE_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Unable to read image")?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_IMAGE_FILE_BYTES {
        return Err("Image exceeds preview limit");
    }
    if FileVersion::from_metadata(&file.metadata().map_err(|_| "Unable to inspect image")?)
        != version
    {
        return Err("Image changed while loading");
    }
    if FileVersion::from_metadata(
        &std::fs::metadata(&key.path).map_err(|_| "Unable to inspect image")?,
    ) != version
    {
        return Err("Image changed while loading");
    }
    if !fresh() {
        return Err("Image selection changed");
    }

    let format = image::guess_format(&bytes).map_err(|_| "Unsupported image format")?;
    let label = match format {
        ImageFormat::Png => "PNG",
        ImageFormat::Jpeg => "JPEG",
        ImageFormat::Gif => "GIF",
        ImageFormat::WebP => "WEBP",
        _ => return Err("Unsupported image format"),
    };
    let dimensions = ImageReader::with_format(Cursor::new(&bytes), format)
        .into_dimensions()
        .map_err(|_| "Invalid image header")?;
    if dimensions.0 == 0
        || dimensions.1 == 0
        || dimensions.0 > 16384
        || dimensions.1 > 16384
        || u64::from(dimensions.0) * u64::from(dimensions.1) > MAX_IMAGE_PIXELS
    {
        return Err("Image exceeds preview pixel limit (16 MP)");
    }
    let mut reader = ImageReader::with_format(Cursor::new(&bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(dimensions.0);
    limits.max_image_height = Some(dimensions.1);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|_| "Unable to decode image")?;
    let (pixel_w, pixel_h) = decoded.dimensions();
    if !fresh() {
        return Err("Image selection changed");
    }

    let (max_w, max_h) = bounded_cells(key.width, key.height);
    // The library's static protocol is resized and encoded here, before the
    // main thread sees it. Its Image widget only renders the finished protocol.
    let picker = Picker::halfblocks();
    let native = if key.protocol.uses_iterm2() {
        // Keep existing tested tmux/Remotode transport and its hard payload cap.
        // The expensive conversion, resizing and sequence validation occur here.
        let (w, h) = fit_cells(pixel_w, pixel_h, max_w, max_h);
        let encoded = if bytes.len() <= MAX_PASSTHROUGH_BASE64_BYTES * 3 / 4 {
            Some(STANDARD.encode(&bytes))
        } else {
            reencode_bounded_png(&decoded.to_rgba8(), w, h)
        };
        encoded.and_then(|base64| key.protocol.format_iterm2(w, h, true, &base64))
    } else {
        None
    };
    if !fresh() {
        return Err("Image selection changed");
    }
    let halfblocks = picker
        .new_protocol(decoded, Rect::new(0, 0, max_w, max_h), Resize::Fit(None))
        .map_err(|_| "Unable to prepare image preview")?;
    let prepared = Arc::new(Prepared {
        format_label: label,
        pixel_w,
        pixel_h,
        file_size: version.size,
        halfblocks,
        native,
    });
    if version.modified.is_some() {
        cache.push_front(CacheEntry {
            key: key.clone(),
            version,
            image: prepared.clone(),
        });
        cache.truncate(CACHE_ENTRIES);
    }
    Ok(prepared)
}

fn bounded_cells(w: u16, h: u16) -> (u16, u16) {
    let w = w.clamp(1, MAX_PREVIEW_CELLS as u16);
    let h = h
        .max(1)
        .min((MAX_PREVIEW_CELLS / u32::from(w)).max(1) as u16);
    (w, h)
}

pub(super) fn is_previewable_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp"
            )
        })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_if_image(
    worker: &ImagePreviewWorker,
    notify: Arc<Notify>,
    revision: u64,
    buffer: &mut Buffer,
    inner: Rect,
    path: &Path,
    file_size: u64,
    bg: Color,
    fg_dim: Color,
    accent: Color,
    occluded: bool,
) -> bool {
    if inner.width < 4 || inner.height < 4 || !is_previewable_image(path) {
        worker.clear();
        return false;
    }
    let protocol = outer_image_protocol::current();
    let key = RequestKey {
        path: path.to_path_buf(),
        file_size,
        revision,
        width: inner.width.saturating_sub(2),
        height: inner.height.saturating_sub(3),
        protocol,
    };
    let outcome = worker.request(key.clone(), notify);
    for y in inner.y..inner.bottom() {
        for x in inner.x..inner.right() {
            let cell = &mut buffer[(x, y)];
            cell.reset();
            cell.set_symbol(" ");
            cell.fg = fg_dim;
            cell.bg = bg;
        }
    }
    let image = match outcome {
        Some(Ok(img)) => img,
        Some(Err(message)) => {
            buffer.set_stringn(
                inner.x,
                inner.y,
                message,
                usize::from(inner.width),
                Style::default().fg(fg_dim).bg(bg),
            );
            return true;
        }
        None => {
            buffer.set_stringn(
                inner.x,
                inner.y,
                "Loading image…",
                usize::from(inner.width),
                Style::default().fg(fg_dim).bg(bg),
            );
            return true;
        }
    };
    let native = image.native.as_ref().filter(|_| !occluded);
    let header = format!(
        " {} · {} × {} · {} ({})",
        image.format_label,
        image.pixel_w,
        image.pixel_h,
        format_size(image.file_size),
        if native.is_some() {
            "native"
        } else {
            "halfblock"
        }
    );
    buffer.set_stringn(
        inner.x,
        inner.y,
        header,
        usize::from(inner.width),
        Style::default().fg(accent).bg(bg),
    );
    let (max_w, max_h) = bounded_cells(key.width, key.height);
    let (draw_w, draw_h) = if native.is_some() {
        fit_cells(image.pixel_w, image.pixel_h, max_w, max_h)
    } else {
        let size = image.halfblocks.area();
        (size.width.min(max_w), size.height.min(max_h))
    };
    let rect = Rect::new(
        inner.x + 1 + (key.width.saturating_sub(draw_w)) / 2,
        inner.y + 2,
        draw_w,
        draw_h,
    )
    .intersection(inner);
    if rect.is_empty() {
        return true;
    }
    if let Some(payload) = native {
        // Native images occupy cells even though the text buffer contains spaces.
        // Mark the backing spaces as forced-width cells; when a later frame returns
        // these cells to ordinary text, the diff option change forces repaint.
        mark_native_rect(buffer, rect);
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        "preview_img".hash(&mut hasher);
        key.path.hash(&mut hasher);
        key.revision.hash(&mut hasher);
        key.file_size.hash(&mut hasher);
        rect.hash(&mut hasher);
        ratatui_crossterm::set_frame_overlay(hasher.finish(), rect.x, rect.y, || {
            Some(payload.clone())
        });
    } else {
        Image::new(&image.halfblocks).render(rect, buffer);
    }
    true
}

fn mark_native_rect(buffer: &mut Buffer, rect: Rect) {
    for y in rect.y..rect.bottom() {
        for x in rect.x..rect.right() {
            buffer[(x, y)].set_diff_option(CellDiffOption::ForcedWidth(std::num::NonZeroU16::MIN));
        }
    }
}

fn reencode_bounded_png(rgba: &RgbaImage, w: u16, h: u16) -> Option<String> {
    let target_w = u32::from(w).saturating_mul(8).max(1);
    let target_h = u32::from(h).saturating_mul(16).max(1);
    let mut scale = (f64::from(target_w) / f64::from(rgba.width()))
        .min(f64::from(target_h) / f64::from(rgba.height()))
        .min(1.0);
    for _ in 0..5 {
        let w = ((f64::from(rgba.width()) * scale).round() as u32).max(1);
        let h = ((f64::from(rgba.height()) * scale).round() as u32).max(1);
        let resized = resize(rgba, w, h, FilterType::Triangle);
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(&resized, w, h, image::ExtendedColorType::Rgba8)
            .ok()?;
        if out.len() <= MAX_PASSTHROUGH_BASE64_BYTES * 3 / 4 {
            return Some(STANDARD.encode(&out));
        }
        scale *= 0.65;
    }
    None
}

fn fit_cells(pixel_w: u32, pixel_h: u32, max_w: u16, max_h: u16) -> (u16, u16) {
    if pixel_w == 0 || pixel_h == 0 {
        return (max_w, max_h);
    }
    // Assume ~8x16 cell pixel geometry (1:2 cell aspect ratio).
    let nat_w = (f64::from(pixel_w) / 8.0).max(1.0);
    let nat_h = (f64::from(pixel_h) / 16.0).max(1.0);
    let scale = (f64::from(max_w) / nat_w)
        .min(f64::from(max_h) / nat_h)
        .min(1.0);
    let w = (nat_w * scale).round().clamp(1.0, f64::from(max_w)) as u16;
    let h = (nat_h * scale).round().clamp(1.0, f64::from(max_h)) as u16;
    (w, h)
}

fn format_size(size: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    if size >= MB {
        format!("{:.1} MiB", size as f64 / MB as f64)
    } else if size >= KB {
        format!("{:.1} KiB", size as f64 / KB as f64)
    } else {
        format!("{size} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_png(path: &Path, w: u32, h: u32, color: image::Rgba<u8>) {
        let img = RgbaImage::from_pixel(w, h, color);
        let mut bytes = Vec::new();
        PngEncoder::new(&mut bytes)
            .write_image(&img, w, h, image::ExtendedColorType::Rgba8)
            .unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn key(path: &Path, revision: u64) -> RequestKey {
        RequestKey {
            path: path.to_path_buf(),
            file_size: std::fs::metadata(path).unwrap().len(),
            revision,
            width: 38,
            height: 9,
            protocol: OuterImageProtocol::Halfblocks,
        }
    }

    fn wait_ready(worker: &ImagePreviewWorker, key: RequestKey, notify: Arc<Notify>) -> Outcome {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(result) = worker.request(key.clone(), notify.clone()) {
                return result;
            }
            assert!(Instant::now() < deadline, "preview timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    #[test]
    fn native_overlay_cells_force_repaint_after_removal() {
        let area = Rect::new(0, 0, 10, 8);
        let native_area = Rect::new(2, 2, 4, 3);
        let blank = Buffer::empty(area);
        let mut native = blank.clone();
        mark_native_rect(&mut native, native_area);
        // An unchanged overlay never rewrites its backing cells.
        assert!(native.diff(&native).is_empty());
        assert_eq!(blank.diff(&native).len(), 12);
        // Even identical spaces must be repainted when the overlay is removed.
        let diff = native.diff(&blank);
        assert_eq!(diff.len(), 12);
        assert!(diff
            .iter()
            .all(|(x, y, _)| native_area.contains((*x, *y).into())));
    }

    #[test]
    fn fits_landscape_and_portrait_images_without_overflow() {
        let (w, h) = fit_cells(1080, 684, 80, 30);
        assert!(w <= 80 && h <= 30 && w > 0 && h > 0);
        let (w2, h2) = fit_cells(400, 1200, 80, 30);
        assert!(w2 <= 80 && h2 <= 30 && h2 == 30);
    }
    #[test]
    fn latest_selection_and_resize_uses_prepared_protocol() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.png");
        let b = dir.path().join("b.png");
        write_png(&a, 1600, 1600, image::Rgba([250, 10, 20, 255]));
        write_png(&b, 24, 48, image::Rgba([20, 140, 220, 255]));
        let worker = ImagePreviewWorker::default();
        let notify = Arc::new(Notify::new());
        assert!(worker.request(key(&a, 1), notify.clone()).is_none());
        assert!(worker.request(key(&b, 2), notify.clone()).is_none());
        let ready = wait_ready(&worker, key(&b, 2), notify.clone()).unwrap();
        assert_eq!((ready.pixel_w, ready.pixel_h), (24, 48));
        assert!(worker.take_ready());
        let mut resized = key(&b, 2);
        resized.width = 1;
        resized.height = 1;
        let smaller = wait_ready(&worker, resized, notify.clone()).unwrap();
        assert_eq!(smaller.halfblocks.area(), Rect::new(0, 0, 1, 1));
        assert!(!Arc::ptr_eq(&ready, &smaller));
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 12));
        assert!(draw_if_image(
            &worker,
            notify.clone(),
            2,
            &mut buf,
            Rect::new(0, 0, 40, 12),
            &b,
            std::fs::metadata(&b).unwrap().len(),
            Color::Black,
            Color::Gray,
            Color::Green,
            true
        ));
        let row0: String = (0..40).map(|x| buf[(x, 0)].symbol()).collect();
        assert!(row0.contains("Loading") || row0.contains("PNG"));
    }
    #[test]
    fn same_size_refresh_invalidates_and_repeated_failure_is_stable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("same.png");
        write_png(&path, 16, 16, image::Rgba([20, 140, 220, 255]));
        let worker = ImagePreviewWorker::default();
        let notify = Arc::new(Notify::new());
        let before_key = key(&path, 1);
        let before = wait_ready(&worker, before_key.clone(), notify.clone()).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        write_png(&path, 16, 16, image::Rgba([220, 140, 20, 255]));
        let after_key = key(&path, 2);
        assert_eq!(before_key.file_size, after_key.file_size);
        let after = wait_ready(&worker, after_key, notify.clone()).unwrap();
        assert!(!Arc::ptr_eq(&before, &after));
        std::fs::write(&path, b"bad image").unwrap();
        let bad = key(&path, 3);
        assert!(wait_ready(&worker, bad.clone(), notify.clone()).is_err());
        assert!(matches!(worker.request(bad, notify), Some(Err(_))));
    }

    #[test]
    fn large_png_and_jpeg_keep_native_payload_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("large.png");
        let mut data = RgbaImage::new(900, 900);
        let mut random = 0x1234abcd_u32;
        for pixel in data.pixels_mut() {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            *pixel = image::Rgba([random as u8, (random >> 8) as u8, (random >> 16) as u8, 255]);
        }
        data.save(&png).unwrap();
        assert!(std::fs::metadata(&png).unwrap().len() > 512 * 1024);
        let mut k = key(&png, 1);
        k.protocol = OuterImageProtocol::Iterm2Tmux;
        let prepared = prepare(&k, &mut VecDeque::new(), || true).unwrap();
        assert!(prepared.native.as_ref().unwrap().len() <= MAX_PASSTHROUGH_BASE64_BYTES + 256);
        let jpg = dir.path().join("test.jpg");
        image::RgbImage::from_pixel(90, 90, image::Rgb([10, 20, 30]))
            .save(&jpg)
            .unwrap();
        let prepared = prepare(&key(&jpg, 2), &mut VecDeque::new(), || true).unwrap();
        assert_eq!(prepared.format_label, "JPEG");
    }
}
