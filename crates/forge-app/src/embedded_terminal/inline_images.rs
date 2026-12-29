//! Capture iTerm2 OSC 1337 inline images emitted by child PTYs (e.g. Codex CLI)
//! and prepare them for Plan A (outer OSC 1337 passthrough) or Plan B (Unicode
//! half-block TrueColor fallback) rendering inside Ratatui.
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{
    codecs::png::PngEncoder,
    imageops::{resize, FilterType},
    ImageEncoder, RgbaImage,
};
use ratatui::style::Color;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

const MAX_OSC_BASE64_BYTES: usize = 8 * 1024 * 1024;
const MAX_DECODED_PIXELS: u64 = 16_777_216;
const MAX_STORED_IMAGES: usize = 16;
/// Keep passthrough base64 safely below tmux's 1 MiB DCS input buffer limit.
const MAX_PASSTHROUGH_BASE64_BYTES: usize = 512 * 1024;

static NEXT_IMAGE_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug)]
struct StoredImage {
    id: u64,
    anchor_row: i64,
    col: u16,
    width: u16,
    height: u16,
    alternate_screen: bool,
    preserve_aspect_ratio: bool,
    png_base64: Arc<String>,
    rgba: Arc<RgbaImage>,
}

/// One inline image mapped into the current terminal viewport.
#[derive(Clone, Debug)]
pub(super) struct VisibleInlineImage {
    #[allow(dead_code)]
    pub id: u64,
    pub row: u16,
    pub col: u16,
    pub width: u16,
    pub height: u16,
    /// True when the full image fits in the viewport without vertical clipping.
    pub fully_visible: bool,
    pub preserve_aspect_ratio: bool,
    pub png_base64: Arc<String>,
    pub rgba: Arc<RgbaImage>,
}

#[derive(Clone, Default)]
pub(super) struct InlineImageStore {
    images: Vec<StoredImage>,
    generation: u64,
}

impl InlineImageStore {
    pub(super) fn clear(&mut self) {
        if !self.images.is_empty() {
            self.images.clear();
            self.generation = self.generation.wrapping_add(1);
        }
    }

    pub(super) fn clear_screen(&mut self, alternate_screen: bool) {
        let before = self.images.len();
        self.images
            .retain(|img| img.alternate_screen != alternate_screen);
        if self.images.len() != before {
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// Parse and store an iTerm2 `OSC 1337;File=...:<base64>` sequence.
    /// Returns true if the OSC was a `1337;File=` sequence (handled).
    pub(super) fn handle_osc(
        &mut self,
        screen: &vt100::Screen,
        discarded_rows: i64,
        params: &[&[u8]],
    ) -> bool {
        if params.first() != Some(&b"1337".as_slice()) || params.len() < 2 {
            return false;
        }
        if !params[1].starts_with(b"File=") {
            return false;
        }
        let Some(parsed) = parse_osc_1337(&params[1..]) else {
            return true;
        };
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.get(), cols.get());
        let (cursor_row, cursor_col) = screen.cursor_position();
        let avail_w = cols.saturating_sub(cursor_col).max(1);
        let avail_h = rows.saturating_sub(cursor_row).max(1);
        let width = parsed
            .width_cells
            .unwrap_or_else(|| default_width_cells(&parsed.rgba, avail_w))
            .clamp(1, avail_w);
        let height = parsed
            .height_cells
            .unwrap_or_else(|| default_height_cells(&parsed.rgba, width, avail_h))
            .clamp(1, avail_h);

        let alternate_screen = screen.alternate_screen();
        let anchor_row = if alternate_screen {
            i64::from(cursor_row)
        } else {
            discarded_rows + screen.scrollback_len() as i64 + i64::from(cursor_row)
        };

        // Evict any earlier image overlapping this rectangle on the same screen.
        let new_r_end = anchor_row.saturating_add(i64::from(height));
        let new_c_end = cursor_col.saturating_add(width);
        self.images.retain(|existing| {
            if existing.alternate_screen != alternate_screen {
                return true;
            }
            let ex_r_end = existing
                .anchor_row
                .saturating_add(i64::from(existing.height));
            let ex_c_end = existing.col.saturating_add(existing.width);
            existing.anchor_row >= new_r_end
                || ex_r_end <= anchor_row
                || existing.col >= new_c_end
                || ex_c_end <= cursor_col
        });

        while self.images.len() >= MAX_STORED_IMAGES {
            self.images.remove(0);
        }

        self.images.push(StoredImage {
            id: NEXT_IMAGE_ID.fetch_add(1, Ordering::Relaxed),
            anchor_row,
            col: cursor_col,
            width,
            height,
            alternate_screen,
            preserve_aspect_ratio: parsed.preserve_aspect_ratio,
            png_base64: Arc::new(parsed.png_base64),
            rgba: Arc::new(parsed.rgba),
        });
        self.generation = self.generation.wrapping_add(1);
        true
    }

    /// Prune images overwritten by non-whitespace text on the active screen
    /// and return all images currently intersecting the viewport.
    pub(super) fn visible_for_screen(
        &mut self,
        screen: &vt100::Screen,
        first_row: i64,
        viewport: (u16, u16),
    ) -> Vec<VisibleInlineImage> {
        let alternate_screen = screen.alternate_screen();
        let (vp_w, vp_h) = viewport;
        if vp_w == 0 || vp_h == 0 || self.images.is_empty() {
            return Vec::new();
        }
        let vp_end_row = first_row.saturating_add(i64::from(vp_h));

        // Drop images that have been overwritten with visible text in the active view.
        let before = self.images.len();
        self.images.retain(|img| {
            if img.alternate_screen != alternate_screen {
                // Keep main-screen images while viewing alternate screen;
                // drop stale alternate-screen images once back on main screen.
                return !img.alternate_screen;
            }
            let img_end_row = img.anchor_row.saturating_add(i64::from(img.height));
            if img_end_row <= first_row || img.anchor_row >= vp_end_row {
                return true;
            }
            let vis_top = img.anchor_row.max(first_row);
            let vis_bottom = img_end_row.min(vp_end_row);
            for abs_r in vis_top..vis_bottom {
                let y = (abs_r - first_row) as u16;
                for x in img.col..img.col.saturating_add(img.width).min(vp_w) {
                    if let Some(cell) = screen.cell(y, x) {
                        let s = cell.contents();
                        if !s.is_empty() && !s.chars().all(char::is_whitespace) {
                            return false;
                        }
                    }
                }
            }
            true
        });
        if self.images.len() != before {
            self.generation = self.generation.wrapping_add(1);
        }

        let mut visible = Vec::new();
        for img in &self.images {
            if img.alternate_screen != alternate_screen {
                continue;
            }
            let img_end_row = img.anchor_row.saturating_add(i64::from(img.height));
            if img_end_row <= first_row || img.anchor_row >= vp_end_row || img.col >= vp_w {
                continue;
            }
            let vis_top = img.anchor_row.max(first_row);
            let vis_bottom = img_end_row.min(vp_end_row);
            let row = (vis_top - first_row) as u16;
            let height = (vis_bottom - vis_top) as u16;
            let width = img.width.min(vp_w.saturating_sub(img.col));
            if width == 0 || height == 0 {
                continue;
            }
            let fully_visible =
                vis_top == img.anchor_row && vis_bottom == img_end_row && width == img.width;
            visible.push(VisibleInlineImage {
                id: img.id,
                row,
                col: img.col,
                width,
                height,
                fully_visible,
                preserve_aspect_ratio: img.preserve_aspect_ratio,
                png_base64: Arc::clone(&img.png_base64),
                rgba: Arc::clone(&img.rgba),
            });
        }
        visible
    }
}

struct ParsedOsc1337 {
    width_cells: Option<u16>,
    height_cells: Option<u16>,
    preserve_aspect_ratio: bool,
    png_base64: String,
    rgba: RgbaImage,
}

fn parse_osc_1337(parts: &[&[u8]]) -> Option<ParsedOsc1337> {
    let total_len: usize = parts.iter().map(|p| p.len() + 1).sum();
    if total_len > MAX_OSC_BASE64_BYTES + 4096 {
        return None;
    }
    let mut joined = Vec::with_capacity(total_len);
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 {
            joined.push(b';');
        }
        joined.extend_from_slice(part);
    }
    let colon = joined.iter().position(|&b| b == b':')?;
    let meta = std::str::from_utf8(&joined[..colon]).ok()?;
    let meta = meta.strip_prefix("File=")?;
    let raw_b64 = &joined[colon + 1..];
    if raw_b64.is_empty() || raw_b64.len() > MAX_OSC_BASE64_BYTES {
        return None;
    }

    let mut inline = false;
    let mut width_cells = None;
    let mut height_cells = None;
    let mut preserve_aspect_ratio = true;
    for pair in meta.split(';') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        match k {
            "inline" => inline = v == "1",
            "width" => width_cells = parse_cell_dimension(v, 8),
            "height" => height_cells = parse_cell_dimension(v, 16),
            "preserveAspectRatio" => preserve_aspect_ratio = v != "0",
            _ => {}
        }
    }
    if !inline {
        return None;
    }

    let cleaned_b64: String = raw_b64
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .map(char::from)
        .collect();
    if !cleaned_b64
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    {
        return None;
    }
    let bytes = STANDARD.decode(&cleaned_b64).ok()?;
    let dyn_img = image::load_from_memory(&bytes).ok()?;
    let rgba = dyn_img.to_rgba8();
    let pixels = u64::from(rgba.width()).checked_mul(u64::from(rgba.height()))?;
    if rgba.width() == 0 || rgba.height() == 0 || pixels > MAX_DECODED_PIXELS {
        return None;
    }

    // Ensure passthrough base64 fits comfortably within tmux's 1 MiB DCS limit.
    let png_base64 = if cleaned_b64.len() <= MAX_PASSTHROUGH_BASE64_BYTES {
        cleaned_b64
    } else {
        reencode_bounded_png(&rgba)?
    };

    Some(ParsedOsc1337 {
        width_cells,
        height_cells,
        preserve_aspect_ratio,
        png_base64,
        rgba,
    })
}

fn parse_cell_dimension(value: &str, px_per_cell: u32) -> Option<u16> {
    if value.eq_ignore_ascii_case("auto") || value.ends_with('%') {
        return None;
    }
    if let Some(px) = value.strip_suffix("px") {
        let px: u32 = px.parse().ok()?;
        let cells = px.div_ceil(px_per_cell).max(1);
        return u16::try_from(cells).ok();
    }
    let cells: u16 = value.parse().ok()?;
    (cells > 0).then_some(cells)
}

fn default_width_cells(rgba: &RgbaImage, max_w: u16) -> u16 {
    let est = rgba.width().div_ceil(8).max(1);
    u16::try_from(est).unwrap_or(max_w).min(max_w)
}

fn default_height_cells(rgba: &RgbaImage, width_cells: u16, max_h: u16) -> u16 {
    let target_w_px = f64::from(width_cells) * 8.0;
    let est_h_px = target_w_px * (f64::from(rgba.height()) / f64::from(rgba.width().max(1)));
    let est_cells = (est_h_px / 16.0).ceil().max(1.0) as u32;
    u16::try_from(est_cells).unwrap_or(max_h).min(max_h)
}

fn reencode_bounded_png(rgba: &RgbaImage) -> Option<String> {
    let mut scale = 0.75_f64;
    for _ in 0..5 {
        let w = ((f64::from(rgba.width()) * scale).round() as u32).max(1);
        let h = ((f64::from(rgba.height()) * scale).round() as u32).max(1);
        let resized = resize(rgba, w, h, FilterType::Triangle);
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(&resized, w, h, image::ExtendedColorType::Rgba8)
            .ok()?;
        let encoded = STANDARD.encode(&out);
        if encoded.len() <= MAX_PASSTHROUGH_BASE64_BYTES {
            return Some(encoded);
        }
        scale *= 0.65;
    }
    None
}

/// Plan B: Render an RGBA image into `(width * height)` half-block (`▀`) cells
/// with 24-bit TrueColor foreground (top pixel) and background (bottom pixel).
pub(super) fn render_halfblocks(rgba: &RgbaImage, width: u16, height: u16) -> Vec<(Color, Color)> {
    let w = u32::from(width);
    let h = u32::from(height);
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let resized = resize(rgba, w, h * 2, FilterType::Triangle);
    let mut cells = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let top = resized.get_pixel(x, y * 2);
            let bot = resized.get_pixel(x, y * 2 + 1);
            cells.push((
                Color::Rgb(top[0], top[1], top[2]),
                Color::Rgb(bot[0], bot[1], bot[2]),
            ));
        }
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU16;

    fn sample_png_base64(w: u32, h: u32) -> String {
        let mut img = RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.put_pixel(x, y, image::Rgba([200, 100, 50, 255]));
            }
        }
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(&img, w, h, image::ExtendedColorType::Rgba8)
            .unwrap();
        STANDARD.encode(&out)
    }

    #[test]
    fn parses_codex_osc_1337_and_prunes_on_text_overwrite() {
        let b64 = sample_png_base64(4, 4);
        let mut parser = vt100::Parser::new(
            NonZeroU16::new(20).unwrap(),
            NonZeroU16::new(80).unwrap(),
            100,
        );
        // Move cursor to row 3, col 10 (1-based: 4;11)
        parser.process(b"\x1b[4;11H");
        let mut store = InlineImageStore::default();
        let last = format!("preserveAspectRatio=0:{b64}");
        let params: [&[u8]; 5] = [
            b"1337",
            b"File=inline=1",
            b"width=20",
            b"height=10",
            last.as_bytes(),
        ];
        assert!(store.handle_osc(parser.screen(), 0, &params));
        let vis = store.visible_for_screen(parser.screen(), 0, (80, 20));
        assert_eq!(vis.len(), 1);
        assert_eq!(
            (vis[0].row, vis[0].col, vis[0].width, vis[0].height),
            (3, 10, 20, 10)
        );
        assert!(vis[0].fully_visible);
        assert!(!vis[0].preserve_aspect_ratio);

        // Writing text outside the image rect keeps the image alive.
        parser.process(b"\x1b[1;1Hheader text");
        let vis = store.visible_for_screen(parser.screen(), 0, (80, 20));
        assert_eq!(vis.len(), 1);

        // Writing text inside the image rect evicts it.
        parser.process(b"\x1b[5;12Hoverwritten");
        let vis = store.visible_for_screen(parser.screen(), 0, (80, 20));
        assert!(vis.is_empty());
    }

    #[test]
    fn halfblocks_match_top_and_bottom_pixel_colors() {
        let mut img = RgbaImage::new(1, 2);
        img.put_pixel(0, 0, image::Rgba([10, 20, 30, 255]));
        img.put_pixel(0, 1, image::Rgba([40, 50, 60, 255]));
        let cells = render_halfblocks(&img, 1, 1);
        assert_eq!(
            cells,
            vec![(Color::Rgb(10, 20, 30), Color::Rgb(40, 50, 60))]
        );
    }
}
