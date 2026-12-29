//! Paint one complete terminal pane into the Ratatui frame buffer.
use super::{inline_images, search::Search, selection, snapshot::RenderSnapshot, to_color};
use crate::outer_image_protocol::OuterImageProtocol;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
};

#[derive(Clone, Copy)]
pub(super) struct Options<'a> {
    pub fg: Color,
    pub bg: Color,
    pub selection: Option<selection::Range>,
    pub host_selection: bool,
    pub block_selection: bool,
    pub search: &'a Search,
    pub image_protocol: OuterImageProtocol,
}

pub(super) fn draw(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &RenderSnapshot,
    options: Options<'_>,
) {
    if area.is_empty() {
        return;
    }
    assert!(buffer.area.contains((area.x, area.y).into()));
    assert!(buffer
        .area
        .contains((area.right() - 1, area.bottom() - 1).into()));
    debug_assert_eq!(snapshot.size, (area.width, area.height));
    let (fg, bg) = (options.fg, options.bg);
    let colors = &snapshot.colors;
    let search_active =
        options.search.open && options.search.revision == Some(snapshot.parser_revision);
    let mut hit_index = if search_active {
        options
            .search
            .hits
            .partition_point(|hit| hit.end < (snapshot.first_row, 0))
    } else {
        0
    };
    let selected_hit = options.search.selected_hit();
    for y in 0..area.height {
        let row_cells = snapshot.row(usize::from(y));
        let offset = buffer.index_of(area.x, area.y + y);
        let output = &mut buffer.content[offset..offset + usize::from(area.width)];
        let row = snapshot.first_row + i64::from(y);
        for (x, (cell, cell_out)) in row_cells.iter().zip(output).enumerate() {
            let x = x as u16;
            let Some(cell) = cell.as_ref() else {
                cell_out.reset();
                cell_out.set_symbol(" ");
                cell_out.fg = fg;
                cell_out.bg = bg;
                continue;
            };
            // Render all VT SGR attributes. Missing inverse/dim/italic/
            // underline made Codex markdown differ from a real terminal.
            let mut attrs = Modifier::empty();
            if cell.bold() {
                attrs |= Modifier::BOLD;
            }
            if cell.dim() {
                attrs |= Modifier::DIM;
            }
            if cell.italic() {
                attrs |= Modifier::ITALIC;
            }
            if cell.underline() {
                attrs |= Modifier::UNDERLINED;
            }
            if cell.inverse() {
                attrs |= Modifier::REVERSED;
            }
            let cell_fg = to_color(cell.fgcolor(), fg, colors);
            let cell_bg = to_color(cell.bgcolor(), bg, colors);
            if options.selection.is_none() && !search_active {
                let symbol = cell.contents();
                cell_out.reset();
                cell_out.set_symbol(if symbol.is_empty() { " " } else { symbol });
                cell_out.fg = cell_fg;
                cell_out.bg = cell_bg;
                cell_out.modifier = attrs;
                continue;
            }
            let mut style = Style::default().fg(cell_fg).bg(cell_bg).add_modifier(attrs);
            if options.selection.is_some_and(|(start, end)| {
                let left = if cell.is_wide_continuation() {
                    x.saturating_sub(1)
                } else {
                    x
                };
                let right = if cell.is_wide() {
                    x.saturating_add(1)
                } else {
                    x
                };
                if options.host_selection && options.block_selection {
                    row >= start.1
                        && row <= end.1
                        && right >= start.0.min(end.0)
                        && left <= start.0.max(end.0)
                } else {
                    (row, right) >= (start.1, start.0) && (row, left) <= (end.1, end.0)
                }
            }) {
                if options.host_selection {
                    style = selection::highlight(style, bg, fg);
                } else {
                    // Native child input keeps its existing visual-only feedback.
                    style = style.add_modifier(Modifier::REVERSED);
                }
            }
            if search_active {
                let point = (row, x);
                // Paint visits cells in increasing order. Advance once
                // through sorted hits, rather than binary searching each cell.
                while options
                    .search
                    .hits
                    .get(hit_index)
                    .is_some_and(|hit| hit.end < point)
                {
                    hit_index += 1;
                }
                if let Some(hit) = options
                    .search
                    .hits
                    .get(hit_index)
                    .filter(|hit| hit.start <= point)
                {
                    style = style
                        .fg(Color::Black)
                        .bg(if selected_hit == Some(*hit) {
                            Color::LightYellow
                        } else {
                            Color::Yellow
                        })
                        .remove_modifier(Modifier::REVERSED);
                }
            }
            let symbol = cell.contents();
            let symbol = if symbol.is_empty() { " " } else { symbol };
            // Ratatui's set_style merges modifiers; reset the cell first
            // so a prior frame's highlight/inverse cannot leak through.
            cell_out.reset();
            cell_out.set_symbol(symbol).set_style(style);
        }
    }
    if !snapshot.inline_images.is_empty() {
        draw_inline_images(buffer, area, snapshot, options, search_active);
    }
}

fn draw_inline_images(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &RenderSnapshot,
    options: Options<'_>,
    search_active: bool,
) {
    for img in &snapshot.inline_images {
        let rect = Rect::new(
            area.x.saturating_add(img.col),
            area.y.saturating_add(img.row),
            img.width,
            img.height,
        )
        .intersection(area);
        if rect.is_empty() {
            continue;
        }
        let allow_plan_a = options.image_protocol.uses_iterm2()
            && img.fully_visible
            && options.selection.is_none()
            && !search_active;
        if allow_plan_a && options.image_protocol.uses_iterm2() {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            "term_img".hash(&mut hasher);
            img.id.hash(&mut hasher);
            rect.x.hash(&mut hasher);
            rect.y.hash(&mut hasher);
            rect.width.hash(&mut hasher);
            rect.height.hash(&mut hasher);
            let overlay_key = hasher.finish();
            for dy in 0..rect.height {
                for dx in 0..rect.width {
                    let cell = &mut buffer[(rect.x + dx, rect.y + dy)];
                    cell.reset();
                    cell.set_symbol(" ");
                }
            }
            ratatui_crossterm::set_frame_overlay(overlay_key, rect.x, rect.y, || {
                options.image_protocol.format_iterm2(
                    rect.width,
                    rect.height,
                    img.preserve_aspect_ratio,
                    &img.png_base64,
                )
            });
            continue;
        }
        let cells = inline_images::render_halfblocks(&img.rgba, rect.width, rect.height);
        for dy in 0..rect.height {
            for dx in 0..rect.width {
                let idx = usize::from(dy) * usize::from(rect.width) + usize::from(dx);
                if let Some(&(fg, bg)) = cells.get(idx) {
                    let cell = &mut buffer[(rect.x + dx, rect.y + dy)];
                    cell.reset();
                    cell.set_symbol("▀");
                    cell.fg = fg;
                    cell.bg = bg;
                }
            }
        }
    }
}

#[cfg(test)]
fn reference(buffer: &mut Buffer, area: Rect, snapshot: &RenderSnapshot, options: Options<'_>) {
    let (fg, bg) = (options.fg, options.bg);
    let colors = &snapshot.colors;
    for y in 0..area.height {
        let row_cells = snapshot.row(usize::from(y));
        for x in 0..area.width {
            let Some(cell) = row_cells[usize::from(x)].as_ref() else {
                let cell = &mut buffer[(area.x + x, area.y + y)];
                cell.reset();
                cell.set_symbol(" ")
                    .set_style(Style::default().fg(fg).bg(bg));
                continue;
            };
            // Render all VT SGR attributes. Missing inverse/dim/italic/
            // underline made Codex markdown differ from a real terminal.
            let mut attrs = Modifier::empty();
            if cell.bold() {
                attrs |= Modifier::BOLD;
            }
            if cell.dim() {
                attrs |= Modifier::DIM;
            }
            if cell.italic() {
                attrs |= Modifier::ITALIC;
            }
            if cell.underline() {
                attrs |= Modifier::UNDERLINED;
            }
            if cell.inverse() {
                attrs |= Modifier::REVERSED;
            }
            let mut style = Style::default()
                .fg(to_color(cell.fgcolor(), fg, colors))
                .bg(to_color(cell.bgcolor(), bg, colors))
                .add_modifier(attrs);
            if options.selection.is_some_and(|(start, end)| {
                let row = snapshot.first_row + i64::from(y);
                let left = if cell.is_wide_continuation() {
                    x.saturating_sub(1)
                } else {
                    x
                };
                let right = if cell.is_wide() {
                    x.saturating_add(1)
                } else {
                    x
                };
                if options.host_selection && options.block_selection {
                    row >= start.1
                        && row <= end.1
                        && right >= start.0.min(end.0)
                        && left <= start.0.max(end.0)
                } else {
                    (row, right) >= (start.1, start.0) && (row, left) <= (end.1, end.0)
                }
            }) {
                if options.host_selection {
                    style = selection::highlight(style, bg, fg);
                } else {
                    // Native child input keeps its existing visual-only feedback.
                    style = style.add_modifier(Modifier::REVERSED);
                }
            }
            if options.search.open && options.search.revision == Some(snapshot.parser_revision) {
                let point = (snapshot.first_row + i64::from(y), x);
                // Sorted hit ranges: binary lookup, no per-cell linear scan.
                let i = options.search.hits.partition_point(|hit| hit.end < point);
                if let Some(hit) = options.search.hits.get(i).filter(|hit| hit.start <= point) {
                    style = style
                        .fg(Color::Black)
                        .bg(if options.search.selected_hit() == Some(*hit) {
                            Color::LightYellow
                        } else {
                            Color::Yellow
                        })
                        .remove_modifier(Modifier::REVERSED);
                }
            }
            let symbol = cell.contents();
            let symbol = if symbol.is_empty() { " " } else { symbol };
            // Ratatui's set_style merges modifiers; reset the cell first
            // so a prior frame's highlight/inverse cannot leak through.
            let cell_out = &mut buffer[(area.x + x, area.y + y)];
            cell_out.reset();
            cell_out.set_symbol(symbol).set_style(style);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embedded_terminal::{
        search::Hit,
        snapshot::{self, Meta},
    };
    use forge_runtime::terminal_colors::TerminalColors;
    use ratatui::buffer::Cell;
    use std::{hint::black_box, time::Instant};

    fn fixture(width: u16, height: u16) -> RenderSnapshot {
        let mut p = vt100::Parser::new(height.try_into().unwrap(), width.try_into().unwrap(), 10);
        let sample = "\x1b[1;2;3;4;7;38;5;12m中文e\u{301}👋\x1b[0m \x1b[38;2;12;34;56;48;5;9mabc\x1b[0m xyz ";
        for y in 1..=height {
            p.process(format!("\x1b[{y};1H").as_bytes());
            for _ in 0..width / 24 {
                p.process(sample.as_bytes());
            }
        }
        let mut colors = TerminalColors::default();
        colors.indexed.insert(12, [91, 92, 93]);
        colors.indexed.insert(9, [42, 43, 44]);
        let screen = p.screen();
        RenderSnapshot::from_rows(
            snapshot::capture(screen, (width, height), Vec::new()),
            (width, height),
            Meta {
                revision: 1,
                parser_revision: 3,
                cursor: screen.cursor_position(),
                hide_cursor: false,
                scrolled_back: false,
                first_row: 10,
                colors,
                inline_images: Vec::new(),
            },
        )
    }

    fn search_fixture(width: u16, height: u16, revision: u64) -> Search {
        let mut hits = vec![Hit {
            start: (9, 0),
            end: (10, 1),
        }];
        for y in 10..10 + i64::from(height) {
            for x in (4..width.saturating_sub(2)).step_by(5) {
                hits.push(Hit {
                    start: (y, x),
                    end: (y, x + 2),
                });
            }
        }
        // Match the production limit of 4096 hits, including the final one.
        hits.truncate(4095);
        // Keep the ranges sorted and include a hit crossing the viewport end.
        hits.push(Hit {
            start: (9 + i64::from(height), width - 1),
            end: (10 + i64::from(height), 0),
        });
        Search {
            open: true,
            revision: Some(revision),
            selected: Some(3),
            hits,
            ..Default::default()
        }
    }

    fn options(search: &Search) -> Options<'_> {
        Options {
            fg: Color::Rgb(200, 201, 202),
            bg: Color::Rgb(9, 8, 7),
            selection: None,
            host_selection: false,
            block_selection: false,
            search,
            image_protocol: OuterImageProtocol::Halfblocks,
        }
    }

    #[test]
    fn paint_matches_reference_with_offsets_wide_cells_colors_and_overlays() {
        let screen = fixture(80, 20);
        let blank_hold = RenderSnapshot::resized_hold(None, (80, 20));
        let resized = RenderSnapshot::resized_hold(Some(&screen), (83, 22));
        let closed = Search::default();
        let hits = search_fixture(80, 20, 3);
        let stale = search_fixture(80, 20, 2);
        let mut cases = Vec::new();
        for search in [&closed, &hits, &stale] {
            cases.push(options(search));
            for (host, block) in [(true, false), (true, true), (false, false)] {
                cases.push(Options {
                    selection: Some(((1, 10), (5, 14))),
                    host_selection: host,
                    block_selection: block,
                    ..options(search)
                });
            }
        }
        for snapshot in [&screen, &blank_hold, &resized] {
            let area = Rect::new(8, 5, snapshot.size.0, snapshot.size.1);
            // Non-zero frame origin, prefilled cells and neighboring widgets.
            let outer = Rect::new(3, 2, 100, 30);
            let mut dirty = Cell::new("!");
            dirty.set_style(
                Style::new()
                    .fg(Color::Green)
                    .bg(Color::Blue)
                    .add_modifier(Modifier::REVERSED),
            );
            dirty.set_diff_option(ratatui::buffer::CellDiffOption::Skip);
            for &opt in &cases {
                let mut expected = Buffer::filled(outer, dirty.clone());
                let mut actual = expected.clone();
                reference(&mut expected, area, snapshot, opt);
                draw(&mut actual, area, snapshot, opt);
                assert_eq!(expected, actual);
                // Overlay removal must reset all stale styles and diff flags.
                reference(&mut expected, area, snapshot, options(&closed));
                draw(&mut actual, area, snapshot, options(&closed));
                assert_eq!(expected, actual);
            }
        }
    }

    #[test]
    fn paint_emits_identical_crossterm_diff_bytes() {
        use ratatui::backend::{Backend, CrosstermBackend};
        fn output(previous: &Buffer, current: &Buffer) -> Vec<u8> {
            let mut bytes = Vec::new();
            {
                let mut backend = CrosstermBackend::new(&mut bytes);
                backend.draw(previous.diff_iter(current)).unwrap();
                Backend::flush(&mut backend).unwrap();
            }
            bytes
        }
        let area = Rect::new(0, 0, 200, 50);
        let screen = fixture(area.width, area.height);
        let closed = Search::default();
        let hits = search_fixture(area.width, area.height, 3);
        let mut a = Buffer::empty(area);
        let mut b = a.clone();
        let mut total = 0;
        for opt in [
            options(&closed),
            options(&closed),
            options(&hits),
            Options {
                selection: Some(((1, 10), (5, 14))),
                host_selection: true,
                ..options(&hits)
            },
            options(&closed),
        ] {
            let mut aa = Buffer::empty(area);
            let mut bb = aa.clone();
            reference(&mut aa, area, &screen, opt);
            draw(&mut bb, area, &screen, opt);
            let expected = output(&a, &aa);
            let actual = output(&b, &bb);
            assert_eq!(expected, actual);
            total += actual.len();
            a = aa;
            b = bb;
        }
        println!("identical Crossterm output: {total} bytes across five frame transitions");
    }

    #[test]
    #[ignore = "manual Release benchmark: VT pane paint including search highlights"]
    fn benchmark_terminal_paint() {
        for (width, height) in [(100, 30), (200, 50), (240, 100)] {
            let screen = fixture(width, height);
            let area = Rect::new(10, 4, width, height);
            let outer = Rect::new(0, 0, width + 20, height + 8);
            let closed = Search::default();
            let hits = search_fixture(width, height, 3);
            for (name, opt) in [
                ("plain", options(&closed)),
                (
                    "selection",
                    Options {
                        selection: Some(((1, 10), (15, 19))),
                        host_selection: true,
                        ..options(&closed)
                    },
                ),
                ("search", options(&hits)),
            ] {
                let mut a = Buffer::empty(outer);
                let mut b = a.clone();
                let mut legacy = Vec::new();
                let mut candidate = Vec::new();
                for n in 0..7 {
                    let mut measure = |new: bool| {
                        let t = Instant::now();
                        for _ in 0..100 {
                            if new {
                                draw(black_box(&mut b), area, black_box(&screen), opt);
                            } else {
                                reference(black_box(&mut a), area, black_box(&screen), opt);
                            }
                        }
                        if new {
                            candidate.push(t.elapsed());
                        } else {
                            legacy.push(t.elapsed());
                        }
                    };
                    if n % 2 == 0 {
                        measure(false);
                        measure(true);
                    } else {
                        measure(true);
                        measure(false);
                    }
                    assert_eq!(a, b);
                }
                legacy.sort();
                candidate.sort();
                let before = legacy[3].as_secs_f64() * 10_000.0;
                let after = candidate[3].as_secs_f64() * 10_000.0;
                println!("{width}x{height} {name} hits={} old_us={before:.3} new_us={after:.3} speedup={:.2}x",opt.search.hits.len(),before/after);
            }
        }
    }
}
