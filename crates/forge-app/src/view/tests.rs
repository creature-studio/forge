//! Workspace rendering and interaction regression tests.
#[test]
fn editor_backdrop_copies_offset_rows_and_keeps_surrounding_cells() {
    let mut source = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 12, 8));
    source.set_string(3, 2, "中文abc", Style::default().fg(Color::Yellow));
    let area = Rect::new(3, 2, 7, 2);
    let mut cached = ratatui::buffer::Buffer::empty(area);
    copy_pane_cells(&source, &mut cached, area);
    let mut target = ratatui::buffer::Buffer::empty(source.area);
    target[(0, 0)].set_symbol("!");
    copy_pane_cells(&cached, &mut target, area);
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            assert_eq!(target[(x, y)], source[(x, y)]);
        }
    }
    assert_eq!(target[(0, 0)].symbol(), "!");
    copy_pane_cells(&source, &mut target, Rect::new(12, 8, 0, 0));
}

#[test]
fn blame_inline_degrades_without_overwriting_code() {
    let full = "Test User · 4d · abcd1234 fix navigation";
    assert_eq!(
        compact_blame_label(full, "Test User", "4d", 60).as_deref(),
        Some(full)
    );
    assert_eq!(
        compact_blame_label(full, "Test User", "4d", 16).as_deref(),
        Some("Test User · 4d")
    );
    assert_eq!(
        compact_blame_label(full, "Test User", "4d", 9).as_deref(),
        Some("Test User")
    );
    assert_eq!(compact_blame_label(full, "Test User", "4d", 5), None);
}

#[test]
fn overview_mapping_stays_in_bounds() {
    assert_eq!(overview_marker_y(0, 100, 10), 0);
    assert_eq!(overview_marker_y(99, 100, 10), 9);
    assert_eq!(overview_marker_y(50, 100, 10), 4);
    assert_eq!(overview_marker_y(200, 100, 10), 9);
    assert_eq!(overview_marker_y(0, 0, 0), 0);
}

#[test]
fn scrollbar_position_top_middle_bottom_and_no_overflow() {
    let palette = workspace_palette();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(12, 12)).unwrap();
    let area = Rect::new(2, 1, 8, 10);
    let capture =
        |terminal: &mut ratatui::Terminal<ratatui::backend::TestBackend>, first, total| {
            terminal
                .draw(|frame| {
                    VerticalScrollbar::new(area, first, total).draw(
                        frame,
                        palette.bg,
                        palette.fg_dim,
                        palette.accent,
                    )
                })
                .unwrap();
            (1..=10)
                .map(|y| terminal.backend().buffer()[(9, y)].symbol().to_owned())
                .collect::<Vec<_>>()
        };
    let top = capture(&mut terminal, 0, 100);
    assert_eq!(top[0], "┃");
    assert_eq!(top[1], "│");
    let middle = capture(&mut terminal, 45, 100);
    assert_eq!(middle[5], "┃");
    let bottom = capture(&mut terminal, 90, 100);
    assert_eq!(bottom[9], "┃");
    // A short document has no track at all.
    let empty = capture(&mut terminal, 0, 10);
    assert!(empty.iter().all(|s| s != "┃" && s != "│"));
}

#[test]
fn theme_presets_have_distinct_backgrounds_and_current_preserves_legacy() {
    assert_eq!(theme_palette(None).bg, workspace_palette().bg);
    assert_eq!(theme_palette(Some("current")).bg, workspace_palette().bg);
    let backgrounds: std::collections::HashSet<_> =
        ["vscode-dark", "vscode-black", "github-dark", "nord"]
            .into_iter()
            .map(|theme| format!("{:?}", theme_palette(Some(theme)).bg))
            .collect();
    assert_eq!(backgrounds.len(), 4);
    assert_eq!(theme_palette(Some("vscode-black")).bg, Color::Rgb(8, 8, 8));
}

use super::*;
use ratatui_kit::test_util::render_frames;

#[tokio::test]
async fn content_context_layout_highlights_crops_and_keeps_mouse_mapping() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("code.rs");
    std::fs::write(
        &path,
        format!(
            "before-context\n{}needle[界]\nafter-context\n",
            "字".repeat(600)
        ),
    )
    .unwrap();
    for width in [130, 70, 24] {
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        app.open_tools(tools::PanelKind::Content);
        let panel = app.tools.panel.as_mut().unwrap();
        panel.input = tui_input::Input::new("needle[界]".into());
        panel.rows = vec![tools::ToolRow {
            label: "code.rs:2 needle[界]".into(),
            value: tools::RowValue::File(path.clone(), 2),
        }];
        app.tools.context_path = Some(path.clone());
        app.tools.content_context = Some(Ok(forge_fs::workspace::ContentContext::load(
            &path,
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap()));
        // Cancel the empty initial search; this frame represents completed results.
        app.tools.pending_read = None;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 26)).unwrap();
        terminal
            .draw(|frame| draw_tools(frame, frame.area(), &mut app, Palette::default()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let screen: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        if width >= 70 {
            assert!(screen.contains("before-context"), "{screen}");
            assert!(screen.contains("after-context"));
            assert!(screen.contains("needle["));
            assert!(screen.contains(":2:601"));
            assert!(buffer
                .content()
                .iter()
                .any(|cell| cell.bg == Palette::default().warning));
        }
        let list = app.tools.panel.as_ref().unwrap().list_area;
        app.handle_tools_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: list.x,
            row: list.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.tools.panel.as_ref().unwrap().selected, 0);
        app.tools.panel.as_mut().unwrap().rows.clear();
        terminal
            .draw(|frame| draw_tools(frame, frame.area(), &mut app, Palette::default()))
            .unwrap();
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(screen.contains("Type to search") || width < 30);
    }
}

fn fixture(root: &Path) -> App {
    let mut app = create_workspace_at(ColorMode::TrueColor, root.to_owned());
    app.files.pending_lists.clear();
    app.scm.pending_status = None;
    app.files.install_listing(
        root.to_owned(),
        vec![Entry {
            id: forge_model::PathId(1),
            name: "中文文件.rs".into(),
            path: root.join("中文文件.rs"),
            kind: EntryKind::File,
        }],
    );
    app.rebuild_visible();
    app.preview_state.preview = Some(Preview {
        path: root.join("中文文件.rs"),
        content: PreviewContent::Text {
            lines: vec!["fn main() {}".into()],
            truncated: false,
            bytes_read: 12,
        },
    });
    app
}

fn text(buffer: &ratatui::buffer::Buffer) -> String {
    visible_text(buffer.content())
}

fn visible_text(cells: &[ratatui::buffer::Cell]) -> String {
    use unicode_width::UnicodeWidthStr;
    let mut skip = 0;
    cells
        .iter()
        .filter_map(|cell| {
            if skip > 0 {
                skip -= 1;
                return None;
            }
            skip = cell.symbol().width().saturating_sub(1);
            Some(cell.symbol())
        })
        .collect()
}

fn markdown_fixture(root: &Path) -> App {
    let mut app = fixture(root);
    let entry = &mut app.files.test_listings_mut().get_mut(root).unwrap()[0];
    entry.name = "README.MD".into();
    entry.path = root.join("README.MD");
    app.rebuild_visible();
    app.preview_state.preview = Some(Preview {
        path: root.join("README.MD"),
        content: PreviewContent::Text {
            lines: vec!["# Markdown 标题".into(), "".into(), "**bold** body".into()],
            truncated: false,
            bytes_read: 42,
        },
    });
    app
}

#[tokio::test]
async fn operation_toast_is_painted_in_right_corner_without_modal_or_focus_change() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    let owner = app.modal_owner();
    let focus = app.session.focus;
    app.notify(
        forge_ui::ToastLevel::Error,
        "Sync failed",
        "Commit or stash local changes.",
    );
    assert_eq!(app.modal_owner(), owner);
    assert_eq!(app.session.focus, focus);
    assert!(app.tools.panel.is_none());
    let buf = render_frames(element!(Workspace(initial: Some(app))), 120, 30, 3);
    let screen = text(&buf);
    assert!(screen.contains("Sync failed"), "{screen}");
    assert!(
        screen.contains("Commit or stash local changes."),
        "{screen}"
    );
    assert!(screen.contains("Copy"), "{screen}");
    let title = (0..30)
        .find(|&y| {
            (0..120)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
                .contains("Sync failed")
        })
        .unwrap();
    assert!(title >= 15, "{screen}");
    assert!(
        (0..120)
            .map(|x| buf[(x, title)].symbol())
            .collect::<String>()
            .find("Sync failed")
            .unwrap()
            >= 65
    );
}

#[tokio::test]
async fn footer_git_chip_shows_upstream_counts_and_opens_independent_panels() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.scm
        .set_status(Some(StatusSnapshot::new(dir.path().to_owned())));
    app.scm.branch = "dev".into();
    app.tools.sync = "dev...origin/dev [ahead 1]".into();

    for width in [100u16, 55, 35] {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 12)).unwrap();
        let mut hitbox = (Rect::default(), Rect::default());
        terminal
            .draw(|frame| {
                hitbox = draw_workspace_footer(
                    frame,
                    Rect::new(0, 9, width, 3),
                    &app,
                    workspace_palette(),
                );
            })
            .unwrap();
        let (branch, sync) = hitbox;
        assert!(branch.width > 0 && sync.width > 0);
        assert_eq!(branch.right(), sync.x);
        assert!(sync.right() <= width);
        assert_eq!(branch.y, 11);
        assert_eq!(sync.y, 11);
        app.layout_state.geometry.git_branch_status = branch;
        app.layout_state.geometry.git_sync_status = sync;
        let line = (0..width)
            .map(|x| terminal.backend().buffer()[(x, 11)].symbol())
            .collect::<String>();
        assert!(line.contains("dev"), "{line}");
        assert!(
            line.contains("↓0") && line.contains("↑1"),
            "tracking counts must remain visible even at width {width}: {line}"
        );
    }

    let chip = git_status_chip(&app, workspace_palette(), 38).unwrap();
    assert_eq!(
        chip.0
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect::<String>(),
        " ⎇ dev ↓0 ↑1 ↻ "
    );
    let branch = app.layout_state.geometry.git_branch_status;
    let sync = app.layout_state.geometry.git_sync_status;
    app.handle_mouse_content(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: branch.right() - 1,
        row: branch.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(tools::PanelKind::Git(forge_git::GitQuery::Branches))
    ));
    assert!(app.scm.pending_write.is_none());
    app.close_tools();
    app.handle_mouse_content(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: sync.x,
        row: sync.y,
        modifiers: KeyModifiers::NONE,
    });
    let menu = app.session.context_menu.as_ref().unwrap();
    assert!(matches!(
        menu.target,
        forge_ui::ContextTarget::RemoteSync { .. }
    ));
    assert_eq!(menu.items.len(), 5);
    assert!(app.scm.pending_write.is_none());
    app.dismiss_menu();
    app.handle_mouse_content(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: sync.x,
        row: sync.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(matches!(
        app.scm.pending_write.as_ref().map(|p| &p.op),
        Some(WriteOp::Sync)
    ));
    assert!(app.tools.panel.is_none());
}

#[tokio::test]
async fn footer_git_chip_handles_no_upstream_and_narrow_or_non_git_windows() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.scm
        .set_status(Some(StatusSnapshot::new(dir.path().to_owned())));
    app.scm.branch = "new-branch".into();
    app.tools.sync = "new-branch".into();
    let (line, width) = git_status_chip(&app, workspace_palette(), 35).unwrap();
    let text = line
        .spans
        .iter()
        .map(|s| s.content.as_ref())
        .collect::<String>();
    assert!(text.contains("new-branch") && text.contains("↻"));
    assert!(
        !text.contains("↑") && !text.contains("↓"),
        "no upstream isn't zero divergence"
    );
    assert!(width <= 35);
    app.tools.sync = "new-branch...origin/new-branch [gone]".into();
    let (line, _) = git_status_chip(&app, workspace_palette(), 40).unwrap();
    assert!(line.spans.iter().any(|s| s.content.contains("gone")));
    assert!(git_status_chip(&app, workspace_palette(), 9).is_none());
    app.scm.set_status(None);
    assert!(git_status_chip(&app, workspace_palette(), 40).is_none());
    app.scm.branch.clear();
    assert!(git_status_chip(&app, workspace_palette(), 40).is_none());
}

#[tokio::test]
async fn diff_heading_open_file_is_clickable_and_keeps_directory_rules() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("中文文件.rs"), "new source\n").unwrap();
    let mut app = fixture(dir.path());
    let mut snapshot = StatusSnapshot::new(dir.path().to_owned());
    snapshot.push_change(
        "中文文件.rs",
        forge_model::GitStatus::Modified,
        DiffSide::Unstaged,
    );
    app.scm.set_status(Some(snapshot));
    app.session.activity = ActivityTab::Git;
    app.session.focus = PaneFocus::Preview;
    app.scm.scm_selected = scm_jump_to_column(&app.scm_rows(), StagingColumn::Unstaged);
    app.set_file_diff(FileDiff {
        full_new_lines: None,
        repo_root: dir.path().to_owned(),
        path: "中文文件.rs".into(),
        side: DiffSide::Unstaged,
        lines: vec![],
    });
    app.preview_state.preview_mode = PreviewMode::Diff;
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
    terminal
        .draw(|frame| {
            let _ = draw_preview_heading(
                frame,
                Rect::new(40, 2, 75, 22),
                &mut app,
                workspace_palette(),
            );
        })
        .unwrap();
    let chip = app.layout_state.geometry.open_file_tab;
    assert_eq!(chip.width, 14);
    let first_line = (chip.x..chip.right())
        .map(|x| terminal.backend().buffer()[(x, chip.y)].symbol())
        .collect::<String>();
    assert!(first_line.contains("Open file"), "{first_line}");
    app.handle_mouse_content(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: chip.x + 3,
        row: chip.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.session.activity, ActivityTab::Files);
    assert_eq!(
        app.files.visible[app.files.selected].entry.path,
        dir.path().join("中文文件.rs")
    );
}

#[test]
fn scrollbar_geometry_matches_thumb_and_bounds() {
    assert_eq!(
        VerticalScrollbar::new(Rect::new(0, 0, 1, 10), 0, 10).geometry(),
        None
    );
    assert_eq!(
        VerticalScrollbar::new(Rect::new(0, 0, 1, 2), 0, 100).geometry(),
        None
    );
    let (thumb, top, max_scroll) = VerticalScrollbar::new(Rect::new(0, 0, 1, 20), 0, 200)
        .geometry()
        .unwrap();
    assert_eq!(thumb, 2);
    assert_eq!(top, 0);
    assert_eq!(max_scroll, 180);
    assert_eq!(
        VerticalScrollbar::new(Rect::new(0, 0, 1, 20), 180, 200)
            .geometry()
            .unwrap()
            .1,
        18
    );
    assert_eq!(
        VerticalScrollbar::new(Rect::new(0, 0, 1, 20), 999, 200)
            .geometry()
            .unwrap()
            .1,
        18
    );
}

#[tokio::test]
async fn preview_scrollbar_click_drag_release_and_clamp() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.preview_state.preview = Some(Preview {
        path: dir.path().join("中文文件.rs"),
        content: PreviewContent::Text {
            lines: (0..200).map(|i| format!("line {i}")).collect(),
            truncated: false,
            bytes_read: 1600,
        },
    });
    app.layout_state.geometry.preview = Rect::new(30, 2, 70, 24);
    app.layout_state.geometry.preview_inner = Rect::new(31, 3, 67, 20);
    app.layout_state.geometry.preview_scrollbar = Rect::new(99, 3, 1, 20);
    let mouse = |kind, column, row| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    // Clicking the bottom track should jump to the last visible page.
    app.handle_mouse_content(mouse(MouseEventKind::Down(MouseButton::Left), 99, 22));
    assert_eq!(app.preview_state.presentation.preview_scroll, 180);
    assert!(matches!(
        app.scrollbar_drag,
        Some((ScrollbarTarget::Preview, _))
    ));
    // Dragging outside the 1-column lane must keep scrolling.
    app.handle_mouse_content(mouse(MouseEventKind::Drag(MouseButton::Left), 90, 3));
    assert_eq!(app.preview_state.presentation.preview_scroll, 0);
    app.handle_mouse_content(mouse(MouseEventKind::Drag(MouseButton::Left), 101, 99));
    assert_eq!(app.preview_state.presentation.preview_scroll, 180);
    app.handle_mouse_content(mouse(MouseEventKind::Up(MouseButton::Left), 101, 99));
    assert!(app.scrollbar_drag.is_none());
    // Releasing the mouse ends capture; subsequent drags don't scroll.
    app.handle_mouse_content(mouse(MouseEventKind::Drag(MouseButton::Left), 101, 3));
    assert_eq!(app.preview_state.presentation.preview_scroll, 180);
    assert!(!app.preview_state.presentation.selection.is_dragging());
}

#[tokio::test]
async fn unwrapped_preview_renders_horizontal_scrollbar_only_when_needed() {
    let dir = tempfile::tempdir().unwrap();
    let render = |wrap, line: &str| {
        let mut app = fixture(dir.path());
        app.config.wrap_code = wrap;
        app.session.focus = PaneFocus::Preview;
        app.preview_state.preview.as_mut().unwrap().content = PreviewContent::Text {
            lines: vec![line.to_owned()],
            truncated: false,
            bytes_read: line.len(),
        };
        let buffer = render_frames(element!(Workspace(initial: Some(app))), 110, 30, 3);
        text(&buffer)
    };
    let wide = render(false, &"very_long_column_".repeat(20));
    assert!(
        wide.contains('━'),
        "unwrapped overflow must paint the thumb"
    );
    let wrapped = render(true, &"very_long_column_".repeat(20));
    assert!(
        !wrapped.contains('━'),
        "wrapping must hide the horizontal bar"
    );
    let short = render(false, "short");
    assert!(
        !short.contains('━'),
        "no overflow must not steal a content row"
    );
}

#[tokio::test]
async fn file_preview_horizontal_scrollbar_click_drag_release_and_clamp() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.config.wrap_code = false;
    app.layout_state.geometry.preview = Rect::new(30, 2, 70, 24);
    app.layout_state.geometry.preview_inner = Rect::new(31, 3, 67, 19);
    app.layout_state.geometry.preview_horizontal_scrollbar = Rect::new(36, 22, 62, 1);
    app.layout_state.geometry.preview_horizontal_max = 180;
    app.session.focus = PaneFocus::List;
    let event = |kind, column, row| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };

    // Track click centers the thumb and immediately moves the viewport.
    app.handle_mouse_content(event(MouseEventKind::Down(MouseButton::Left), 97, 22));
    assert_eq!(app.preview_state.presentation.preview_scroll_x, 180);
    assert_eq!(app.session.focus, PaneFocus::Preview);
    assert!(matches!(
        app.scrollbar_drag,
        Some((ScrollbarTarget::PreviewHorizontal, _))
    ));
    assert!(!app.preview_state.presentation.selection.is_dragging());
    // Capture stays alive far outside the lane, in either direction.
    app.handle_mouse_content(event(MouseEventKind::Drag(MouseButton::Left), 0, 90));
    assert_eq!(app.preview_state.presentation.preview_scroll_x, 0);
    app.handle_mouse_content(event(MouseEventKind::Drag(MouseButton::Left), 999, 0));
    assert_eq!(app.preview_state.presentation.preview_scroll_x, 180);
    app.handle_mouse_content(event(MouseEventKind::Up(MouseButton::Left), 0, 90));
    assert_eq!(app.preview_state.presentation.preview_scroll_x, 0);
    assert!(app.scrollbar_drag.is_none());
    app.handle_mouse_content(event(MouseEventKind::Drag(MouseButton::Left), 999, 0));
    assert_eq!(app.preview_state.presentation.preview_scroll_x, 0);
    assert!(!app.preview_state.presentation.selection.is_dragging());

    // A hidden/disabled bar is not a mouse target.
    app.layout_state.geometry.preview_horizontal_scrollbar = Rect::default();
    app.layout_state.geometry.preview_horizontal_max = 0;
    app.handle_mouse_content(event(MouseEventKind::Down(MouseButton::Left), 97, 22));
    assert!(app.scrollbar_drag.is_none());
}

#[tokio::test]
async fn git_diff_horizontal_scrollbar_shares_preview_offset_and_capture() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.session.activity = ActivityTab::Git;
    app.preview_state.preview_mode = PreviewMode::Diff;
    app.layout_state.geometry.preview = Rect::new(30, 2, 70, 24);
    app.layout_state.geometry.preview_inner = Rect::new(31, 3, 67, 19);
    app.layout_state.geometry.preview_horizontal_scrollbar = Rect::new(31, 22, 68, 1);
    app.layout_state.geometry.preview_horizontal_max = 100;
    let event = |kind, column| MouseEvent {
        kind,
        column,
        row: 22,
        modifiers: KeyModifiers::NONE,
    };
    app.handle_mouse(event(MouseEventKind::Down(MouseButton::Left), 98));
    assert_eq!(app.preview_state.presentation.preview_scroll_x, 100);
    assert!(matches!(
        app.scrollbar_drag,
        Some((ScrollbarTarget::PreviewHorizontal, _))
    ));
    app.handle_mouse(event(MouseEventKind::Drag(MouseButton::Left), 31));
    assert_eq!(app.preview_state.presentation.preview_scroll_x, 0);
    app.handle_mouse(event(MouseEventKind::Up(MouseButton::Left), 31));
    assert!(app.scrollbar_drag.is_none());
}

#[tokio::test]
async fn files_sidebar_scrollbar_captures_far_horizontal_drag() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    // A long tree is necessary: a list fitting entirely in the viewport
    // has no thumb and should not consume mouse events.
    let row = app.files.visible[0].clone();
    app.files.visible = vec![row; 200];
    app.files.follow_selection = true;
    app.layout_state.geometry.list = Rect::new(0, 2, 30, 24);
    app.layout_state.geometry.list_inner = Rect::new(0, 3, 29, 20);
    app.layout_state.geometry.sidebar_scrollbar = Rect::new(29, 2, 1, 24);
    let event = |kind, column, row| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    // The scrollbar takes control and disables follow-selection.
    app.handle_mouse(event(MouseEventKind::Down(MouseButton::Left), 29, 25));
    assert!(matches!(
        app.scrollbar_drag,
        Some((ScrollbarTarget::Sidebar, _))
    ));
    assert!(!app.files.follow_selection);
    assert_eq!(app.files.scroll, 176);
    // Pointer is now far away, over the preview and then the header.
    app.handle_mouse(event(MouseEventKind::Drag(MouseButton::Left), 110, 1));
    assert_eq!(app.files.scroll, 0);
    app.handle_mouse(event(MouseEventKind::Drag(MouseButton::Left), 0, 300));
    assert_eq!(app.files.scroll, 176);
    // Release outside the sidebar ends the global capture.
    app.handle_mouse(event(MouseEventKind::Up(MouseButton::Left), 110, 300));
    assert!(app.scrollbar_drag.is_none());
}

#[tokio::test]
async fn git_sidebar_scrollbar_reuses_same_drag_behavior() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    let mut status = StatusSnapshot::new(dir.path().to_owned());
    for i in 0..120 {
        status.push_change(
            format!("file-{i:03}.rs"),
            forge_model::GitStatus::Modified,
            DiffSide::Unstaged,
        );
    }
    app.scm.set_status(Some(status));
    app.session.activity = ActivityTab::Git;
    app.scm.follow_selection = true;
    let total = app.scm_rows().len();
    assert!(total > 25);
    app.layout_state.geometry.list = Rect::new(0, 2, 30, 24);
    app.layout_state.geometry.list_inner = Rect::new(0, 3, 29, 20);
    app.layout_state.geometry.sidebar_scrollbar = Rect::new(29, 2, 1, 24);
    let event = |kind, column, row| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    app.handle_mouse(event(MouseEventKind::Down(MouseButton::Left), 29, 25));
    assert!(!app.scm.follow_selection);
    assert!(app.scm.scroll_scm > 0);
    app.handle_mouse(event(MouseEventKind::Drag(MouseButton::Left), 110, 0));
    assert_eq!(app.scm.scroll_scm, 0);
    app.handle_mouse(event(MouseEventKind::Up(MouseButton::Left), 110, 0));
    assert!(app.scrollbar_drag.is_none());
}

#[tokio::test]
async fn git_diff_scrollbar_moves_shared_split_viewport() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.session.activity = ActivityTab::Git;
    app.preview_state.preview_mode = PreviewMode::Diff;
    app.preview_state.file_diff = Some(FileDiff {
        full_new_lines: None,
        repo_root: dir.path().to_owned(),
        path: "中文文件.rs".into(),
        side: DiffSide::Unstaged,
        lines: vec![],
    });
    app.preview_state.set_test_diff_row_count(240);
    app.layout_state.geometry.preview = Rect::new(30, 2, 70, 24);
    app.layout_state.geometry.preview_inner = Rect::new(31, 3, 67, 20);
    app.layout_state.geometry.preview_scrollbar = Rect::new(99, 3, 1, 20);
    let event = |kind, y| MouseEvent {
        kind,
        column: 99,
        row: y,
        modifiers: KeyModifiers::NONE,
    };
    app.handle_mouse_content(event(MouseEventKind::Down(MouseButton::Left), 22));
    assert_eq!(app.preview_state.presentation.preview_scroll, 220);
    assert_eq!(app.session.focus, PaneFocus::Preview);
    app.handle_mouse_content(event(MouseEventKind::Drag(MouseButton::Left), 3));
    assert_eq!(app.preview_state.presentation.preview_scroll, 0);
    app.handle_mouse_content(event(MouseEventKind::Up(MouseButton::Left), 3));
    assert!(app.scrollbar_drag.is_none());
}

#[tokio::test]
async fn markdown_edit_chip_opens_editor_in_preview() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("README.MD"), "# Markdown 标题").unwrap();
    let mut app = markdown_fixture(dir.path());
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 14)).unwrap();
    terminal
        .draw(|frame| {
            draw_preview_heading(frame, frame.area(), &mut app, workspace_palette());
        })
        .unwrap();
    let tab = app.layout_state.geometry.markdown_code_tab;
    assert!(tab.width > 0);
    assert!(app.layout_state.geometry.edit_file_tab.is_empty());
    assert!(text(terminal.backend().buffer()).contains("Edit"));
    app.handle_mouse_content(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: tab.x + 1,
        row: tab.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.editing.active());
    assert!(app.editing.in_preview);
    assert_eq!(app.session.focus, PaneFocus::Preview);
}

#[tokio::test]
async fn markdown_tabs_switch_source_with_mouse_and_keyboard() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("README.MD"),
        "# Markdown 标题\n\n**bold** body",
    )
    .unwrap();
    let mut app = markdown_fixture(dir.path());
    assert!(app.markdown_available());
    assert!(matches!(
        preview_content(&app).1,
        PreviewView::Markdown { .. }
    ));
    assert!(app.context_shortcuts().iter().any(|s| s.key == "F3"));
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 10)).unwrap();
    terminal
        .draw(|frame| {
            let body = draw_preview_heading(frame, frame.area(), &mut app, workspace_palette());
            assert_eq!(body, Rect::new(0, 2, 40, 8));
        })
        .unwrap();
    let tab = app.layout_state.geometry.markdown_code_tab;
    assert_eq!(tab.y, 0);
    assert!(app.layout_state.geometry.markdown_preview_tab.x >= 40 / 2 - 4);
    assert!(text(terminal.backend().buffer()).contains("F3"));
    app.preview_state.presentation.preview_scroll = 10;
    app.handle_mouse_content(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: tab.x + 1,
        row: tab.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.editing.active());
    assert!(app.editing.in_preview);
    assert_eq!(app.session.focus, PaneFocus::Preview);
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while app.editing.view.is_none() {
            app.poll_editor();
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    app.handle_key(KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE));
    assert!(!app.editing.active());
    assert!(!app.preview_state.markdown_code);
    // Clicking the selected tab preserves the current position.
    let tab = app.layout_state.geometry.markdown_preview_tab;
    app.preview_state.presentation.preview_scroll = 2;
    app.handle_mouse_content(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: tab.x + 1,
        row: tab.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.preview_state.presentation.preview_scroll, 2);
    app.preview_state.preview_mode = PreviewMode::Diff;
    app.handle_key(KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE));
    assert!(!app.preview_state.markdown_code);
    assert!(!app.markdown_available());
    app = fixture(dir.path());
    assert!(!app.markdown_available());
    app.handle_key(KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE));
    assert!(!app.preview_state.markdown_code);
}

#[tokio::test]
async fn markdown_renders_preview_and_code_at_all_workspace_sizes() {
    let dir = tempfile::tempdir().unwrap();
    for (width, height) in [(120, 24), (50, 14), (24, 8), (8, 4), (1, 1)] {
        for code in [false, true] {
            let mut app = markdown_fixture(dir.path());
            app.session.focus = PaneFocus::Preview;
            app.preview_state.markdown_code = code;
            let buffer = render_frames(element!(Workspace(initial: Some(app))), width, height, 3);
            if width >= 50 {
                let screen = text(&buffer);
                assert!(
                    screen.contains("Preview") && screen.contains("Edit"),
                    "{screen}"
                );
                assert_eq!(screen.contains("# Markdown"), code, "{screen}");
                assert_eq!(screen.contains("**bold**"), code, "{screen}");
            }
            if width >= 28 {
                // Activity Bar reserves four columns
                let footer_height = if height >= 12 { 3 } else { 2 };
                let pane_height = height - 1 - footer_height;
                // The transient document tab reuses the old heading gap.
                let heading_y = 1 + u16::from(pane_height >= 6);
                if pane_height >= 6 {
                    let tab = (0..width)
                        .map(|x| buffer[(x, 1)].symbol())
                        .collect::<String>();
                    assert!(tab.contains("README.MD"), "{tab}");
                }
                let heading = (0..width)
                    .map(|x| buffer[(x, heading_y)].symbol())
                    .collect::<String>();
                assert!(heading.contains("Edit"), "{heading}");
                // The first content line follows the usual heading gap.
                let content_y = 2 + u16::from(pane_height >= 6);
                let first_content = (0..width)
                    .map(|x| buffer[(x, content_y)].symbol())
                    .collect::<String>();
                assert!(first_content.contains("Markdown"), "{first_content}");
            }
        }
    }
}

#[tokio::test]
async fn markdown_reveal_uses_source_lines_and_refresh_clears_layout() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = markdown_fixture(dir.path());
    let path = dir.path().join("README.MD");
    app.navigation.request(path.clone(), 3, PaneFocus::Preview);
    let preview = app.preview_state.preview.clone().unwrap();
    app.apply_preview_result(path, Ok(Ok(preview)));
    assert!(app.preview_state.markdown_code);
    assert_eq!(app.preview_state.presentation.preview_scroll, 2);
    assert_eq!(app.preview_source_line(), 3);
    app.set_markdown_code(false);
    app.preview_state.presentation.markdown.ensure(
        &["text ".repeat(50)],
        false,
        250,
        12,
        &forge_theme::Theme::default(),
    );
    let total = app.preview_total_lines();
    assert!(total > 3);
    app.layout_state.geometry.preview_inner = Rect::new(0, 0, 12, 3);
    app.scroll_preview(isize::MAX);
    assert_eq!(app.preview_state.presentation.preview_scroll, total - 3);
    assert_eq!(app.preview_source_line(), 1);
    app.request_preview_for_selection();
    assert_eq!(app.preview_state.presentation.markdown.line_count(), 0);
}

#[tokio::test]
async fn sticky_title_click_jumps_to_directory_without_replacing_preview() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    let original_preview = app.preview_state.preview.clone();
    let mut file = app.files.visible[0].clone();
    file.depth = 1;
    let folder = TreeRow {
        entry: Entry {
            id: forge_model::PathId(77),
            name: "src".into(),
            path: dir.path().join("src"),
            kind: EntryKind::Directory,
        },
        depth: 0,
        expanded: true,
    };
    app.files.visible = vec![folder, file];
    app.files.selected = 1;
    app.files.scroll = 1;
    app.files.sticky_headers = vec![0];
    app.layout_state.geometry.list = Rect::new(0, 2, 30, 15);
    app.layout_state.geometry.list_inner = Rect::new(0, 2, 30, 15);
    app.handle_mouse_content(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 5,
        row: 2,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.files.selected, 0);
    assert_eq!(app.files.scroll, 0);
    assert_eq!(app.preview_state.preview, original_preview);
    assert!(
        app.files.expanded.is_empty(),
        "sticky click should not toggle folder"
    );
}

#[tokio::test]
async fn files_view_omits_sidebar_count_and_footer_position() {
    let dir = tempfile::tempdir().unwrap();
    let app = fixture(dir.path());
    let count = app.files.visible.len();
    assert!(count > 0);
    let buffer = render_frames(element!(Workspace(initial: Some(app))), 120, 30, 3);
    let screen = text(&buffer);
    assert!(screen.contains("EXPLORER"), "{screen}");
    assert!(!screen.contains(&format!("Files  {count}")), "{screen}");
    assert!(!screen.contains("Files  1 /"), "{screen}");
}

#[test]
fn semantic_chrome_surfaces_preserve_preview_and_terminal_colors() {
    for name in [
        "current",
        "vscode-dark",
        "vscode-black",
        "github-dark",
        "nord",
    ] {
        let p = theme_palette(Some(name));
        let header = pane_palette(p, PaneKind::Header);
        let sidebar = pane_palette(p, PaneKind::Sidebar);
        assert_ne!(header.bg, p.bg, "{name}");
        assert_ne!(sidebar.bg, p.bg, "{name}");
        assert_eq!(sidebar, pane_palette(p, PaneKind::AgentSidebar));
        assert_eq!(p, pane_palette(p, PaneKind::Preview));
        assert_eq!(p, pane_palette(p, PaneKind::Terminal));
        assert_eq!(sidebar.selection, p.selection);
        assert_eq!(header.accent, p.accent);
    }
}

#[tokio::test]
async fn workspace_uses_one_divider_and_neutral_full_width_selection() {
    let dir = tempfile::tempdir().unwrap();
    let app = fixture(dir.path());
    let palette = theme_palette(app.config.theme.as_deref());
    let buffer = render_frames(element!(Workspace(initial: Some(app))), 120, 30, 3);
    let screen = text(&buffer);
    assert!(screen.contains("EXPLORER"), "{screen}");
    assert!(screen.contains("中文文件.rs"), "{screen}");
    assert!(screen.contains("fn main() {}"), "{screen}");
    assert!(
        buffer
            .content()
            .iter()
            .any(|cell| cell.fg == palette.accent),
        "focused accents should use the configured palette {:?} (marker {:?})",
        palette.accent,
        buffer[(0, 2)].fg
    );
    assert_eq!(
        buffer[(1, 3)].bg,
        pane_palette(palette, PaneKind::ActivityBar).bg
    );
    assert_eq!(buffer[(35, 4)].symbol(), "│", "single Sidebar divider");
    assert!(
        screen.contains('›'),
        "selected row should retain focus marker"
    );
    assert!(
        buffer
            .content()
            .iter()
            .any(|cell| cell.bg == palette.selection),
        "selected row must have visible contrast"
    );
    assert!(!screen.contains('┌') && !screen.contains('┐'), "{screen}");
    assert!(!buffer.content().iter().any(|cell| cell.bg == Color::Cyan));
}

#[tokio::test]
async fn sidebar_history_renders_lanes_badges_and_commit_files() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    let head = forge_git::GraphCommit {
        id: "a".repeat(40),
        short: "aaaaaaa".into(),
        parents: vec!["b".repeat(40)],
        refs: vec![
            forge_git::GraphRef {
                name: "main".into(),
                kind: forge_git::GraphRefKind::LocalBranch,
            },
            forge_git::GraphRef {
                name: "HEAD".into(),
                kind: forge_git::GraphRefKind::Head,
            },
        ],
        author: "fxh".into(),
        time: 1_700_000_000,
        subject: "feat: sidebar history".into(),
    };
    let base = forge_git::GraphCommit {
        id: "b".repeat(40),
        short: "bbbbbbb".into(),
        parents: Vec::new(),
        refs: Vec::new(),
        author: "fxh".into(),
        time: 1_699_000_000,
        subject: "chore: base".into(),
    };
    let oid = head.id.clone();
    app.session.activity = ActivityTab::Git;
    app.history.set_expanded(true);
    app.history.seed(vec![head, base]);
    app.history.test_files_mut().insert(
        oid.clone(),
        vec![forge_git::CommitChange {
            path: "crates/forge-ui/src/graph.rs".into(),
            old_path: None,
            kind: forge_git::CommitChangeKind::Modified,
        }],
    );
    app.history.test_expanded_commits_mut().insert(oid.clone());
    for dir in ["crates", "crates/forge-ui", "crates/forge-ui/src"] {
        app.history
            .test_expanded_dirs_mut()
            .insert(forge_ui::dir_key(&oid, dir));
    }

    let buffer = render_frames(element!(Workspace(initial: Some(app))), 140, 32, 3);
    let screen = text(&buffer);
    assert!(screen.contains("HISTORY"), "{screen}");
    // Subjects are truncated to the pane width, so match a prefix.
    assert!(screen.contains("feat: sideb"), "{screen}");
    assert!(screen.contains("chore: base"), "{screen}");
    assert!(screen.contains("main"), "{screen}");
    assert!(
        screen.contains("crates") && screen.contains("graph.rs"),
        "{screen}"
    );
    assert!(screen.contains('●'), "{screen}");
}

#[tokio::test]
async fn footer_shows_local_actions_instead_of_global_history_entry() {
    let dir = tempfile::tempdir().unwrap();
    for width in [100, 110, 130] {
        let app = fixture(dir.path());
        let screen = text(&render_frames(
            element!(Workspace(initial: Some(app))),
            width,
            30,
            3,
        ));
        let footer = screen.lines().find(|l| l.contains("Help")).unwrap_or("");
        assert!(
            footer.contains("Tab Preview")
                && !footer.contains("G History")
                && !footer.contains("Ctrl-P"),
            "files w={width}: {footer}"
        );
    }
    // Git list advertises navigation in that list, not global commands.
    let mut app = fixture(dir.path());
    app.enter_git_sidebar();
    let screen = text(&render_frames(
        element!(Workspace(initial: Some(app))),
        100,
        30,
        3,
    ));
    let footer = screen.lines().find(|l| l.contains("Help")).unwrap_or("");
    assert!(
        footer.contains("Tab Preview") && !footer.contains("G History"),
        "{footer}"
    );
    let mut app = fixture(dir.path());
    assert!(app.history.expanded());
    app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::ALT));
    assert!(app.in_git_sidebar());
    assert!(app.history.expanded());
}

#[tokio::test]
async fn narrow_workspace_shows_focused_preview_and_handles_tiny_sizes() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.session.focus = PaneFocus::Preview;
    let buffer = render_frames(element!(Workspace(initial: Some(app))), 45, 12, 3);
    assert!(text(&buffer).contains("fn main() {}"));
    for (w, h) in [(1, 1), (1, 12), (20, 3), (40, 12), (79, 10), (80, 12)] {
        let _ = render_frames(
            element!(Workspace(initial: Some(fixture(dir.path())))),
            w,
            h,
            3,
        );
    }
}

#[tokio::test]
async fn footer_shortcut_row_follows_file_find_keyboard_focus() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.session.focus = PaneFocus::Preview;
    app.preview_state.find.open = true;
    app.preview_state.find.input_active = true;
    app.preview_state.find.path = dir.path().join("中文文件.rs");

    let keys = footer_shortcuts(&app, 120)
        .into_iter()
        .map(|shortcut| shortcut.key)
        .collect::<Vec<_>>();
    assert_eq!(
        keys,
        ["Enter", "Shift+Enter", "Alt+C", "Alt+W", "Alt+R", "Esc"]
    );
    assert!(file_find_has_focus(&app));
    let rendered = text(&render_frames(
        element!(Workspace(initial: Some(app))),
        120,
        28,
        3,
    ));
    for text in [
        "Enter",
        "Next",
        "Shift+Enter",
        "Prev",
        "Alt+C",
        "Case",
        "Alt+W",
        "Word",
        "Alt+R",
        "Regex",
        "Esc",
        "Close",
    ] {
        assert!(rendered.contains(text), "missing {text} in {rendered}");
    }

    let mut app = fixture(dir.path());
    app.session.focus = PaneFocus::Preview;
    app.preview_state.find.open = true;
    app.preview_state.find.input_active = true;
    let compact = footer_shortcuts(&app, 65);
    assert!(compact.iter().any(|key| key.key == "Enter"));
    assert!(compact.iter().any(|key| key.key == "Shift+Enter"));
    assert!(compact.iter().any(|key| key.key == "Esc"));
    assert!(compact.iter().all(|key| key.key != "F4" && key.key != "?"));

    app.preview_state.find.input_active = false;
    assert!(!file_find_has_focus(&app));
    let unfocused = footer_shortcuts(&app, 120);
    assert!(unfocused.iter().any(|key| key.key == "Esc"));
    assert!(unfocused.iter().all(|key| key.key != "Ctrl-F"));

    app.preview_state.find.input_active = true;
    app.preview_state.find.open = false;
    assert!(!file_find_has_focus(&app));
}

#[tokio::test]
async fn footer_preserves_errors_and_changes_shortcuts_with_context() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.session.status = "commit failed: rejected".into();
    app.session.activity = ActivityTab::Git;
    let palette = theme_palette(app.config.theme.as_deref());
    let buffer = render_frames(element!(Workspace(initial: Some(app))), 100, 25, 3);
    let screen = text(&buffer);
    assert!(screen.contains("commit failed: rejected"), "{screen}");
    assert!(
        screen.contains("Tab Preview") && screen.contains("F5 Help"),
        "{screen}"
    );
    assert!(!screen.contains("s/u"), "{screen}");
    assert_eq!(buffer[(2, 23)].fg, palette.error);
    let mut app = fixture(dir.path());
    app.session.focus = PaneFocus::Preview;
    let buffer = render_frames(element!(Workspace(initial: Some(app))), 80, 20, 3);
    let screen = text(&buffer);
    assert!(
        screen.contains("j/k") && screen.contains("Scroll"),
        "{screen}"
    );
    assert!(screen.contains("F5 Help"), "{screen}");
}

#[tokio::test]
async fn files_and_git_keep_separate_previews_without_rendering_directory_details() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    let original = app.preview_state.preview.clone();
    app.preview_state.presentation.preview_scroll = 2;
    app.files
        .test_listings_mut()
        .get_mut(dir.path())
        .unwrap()
        .insert(
            0,
            Entry {
                id: forge_model::PathId(3),
                name: "src".into(),
                path: dir.path().join("src"),
                kind: EntryKind::Directory,
            },
        );
    app.rebuild_visible();
    app.files.selected = 0; // Deliberately select a directory.
    app.enter_git_sidebar();
    assert!(matches!(app.preview_state.preview_mode, PreviewMode::Diff));
    app.preview_state.preview = None;
    app.leave_git_sidebar();
    assert_eq!(app.preview_state.preview, original);
    assert_eq!(app.preview_state.presentation.preview_scroll, 2);
    assert!(app.files.pending_lists.is_empty());
    assert!(app.preview_state.pending_preview.is_none());
}

#[tokio::test]
async fn agent_sidebar_scrolls_to_all_sessions_without_visible_numbers() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    for _ in 0..5 {
        app.open_terminal_tab();
    }
    let ids = app.agent_session_ids();
    let first = ids[0];
    let last = *ids.last().unwrap();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(30, 9)).unwrap();
    let paint = |terminal: &mut ratatui::Terminal<ratatui::backend::TestBackend>, app: &mut App| {
        app.agent_hits.clear();
        terminal
            .draw(|f| draw_agent_sidebar(f, Rect::new(0, 0, 25, 9), app, workspace_palette()))
            .unwrap();
    };
    paint(&mut terminal, &mut app);
    assert!(app
        .agent_hits
        .iter()
        .any(|(_, action)| *action == desktop::AgentAction::Select(last)));
    assert!(app.desktop.agent_list_offset > 0);
    assert!(!text(terminal.backend().buffer()).contains(&format!("#{last}")));
    let area = app.desktop.agent_list_area;
    for _ in 0..4 {
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: area.x,
            row: area.y,
            modifiers: KeyModifiers::NONE,
        });
    }
    paint(&mut terminal, &mut app);
    assert!(app
        .agent_hits
        .iter()
        .any(|(_, action)| *action == desktop::AgentAction::Select(first)));
    assert_eq!(app.terminals.active.as_ref().unwrap().id, last);
}

#[tokio::test]
async fn agent_hover_highlights_both_session_rows_and_only_that_session() {
    use desktop::AgentAction;

    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.open_terminal_tab();
    app.open_terminal_tab();
    let ids = app.agent_session_ids();
    let [first, second] = ids[..] else {
        panic!("expected two sessions");
    };
    assert!(app.rename_agent_session(first, "First task"));
    assert!(app.rename_agent_session(second, "Second task"));
    let palette = workspace_palette();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(32, 16)).unwrap();
    let paint = |terminal: &mut ratatui::Terminal<ratatui::backend::TestBackend>, app: &mut App| {
        app.agent_hits.clear();
        terminal
            .draw(|f| draw_agent_sidebar(f, Rect::new(0, 0, 25, 16), app, workspace_palette()))
            .unwrap();
    };
    paint(&mut terminal, &mut app);
    let regions = |app: &App, id| {
        app.agent_hits
            .iter()
            .filter_map(|(rect, action)| (*action == AgentAction::Select(id)).then_some(*rect))
            .collect::<Vec<_>>()
    };
    let first_rows = regions(&app, first);
    let second_rows = regions(&app, second);
    assert_eq!(first_rows.len(), 2);
    assert_eq!(second_rows.len(), 2);
    assert_eq!(second_rows[0].y + 1, second_rows[1].y);
    let rail = mix_surface(palette.selection, palette.accent, 70);
    for hovered in &first_rows {
        app.agent_hits.hover_at(hovered.x + 3, hovered.y);
        paint(&mut terminal, &mut app);
        let buf = terminal.backend().buffer();
        for rect in &first_rows {
            assert_eq!(buf[(rect.x + 3, rect.y)].bg, agent_hover_surface(palette));
            assert!(!buf[(rect.x + 3, rect.y)]
                .modifier
                .contains(Modifier::UNDERLINED));
            assert_eq!(
                app.agent_hits.action_at(rect.x + 3, rect.y),
                Some(AgentAction::Select(first))
            );
        }
        for rect in &second_rows {
            let rail_cell = &buf[(rect.x, rect.y)];
            assert_eq!(rail_cell.symbol(), " ");
            assert_eq!(rail_cell.bg, rail);
            assert_eq!(buf[(rect.x + 3, rect.y)].bg, palette.selection);
        }
        for rect in &first_rows {
            assert_ne!(buf[(rect.x, rect.y)].bg, rail);
        }
    }
    app.agent_hits.clear_hover();
    paint(&mut terminal, &mut app);
    for rect in &first_rows {
        assert_eq!(
            terminal.backend().buffer()[(rect.x + 3, rect.y)].bg,
            palette.bg
        );
    }
    assert_eq!(app.terminals.active.as_ref().unwrap().id, second);
}

#[tokio::test]
async fn agent_manual_order_and_groups_survive_explicit_restore() {
    use desktop::AgentAction;
    let dir = tempfile::tempdir().unwrap();
    let root = terminal_sessions::TerminalSessions::root_key(dir.path());
    let mut app = fixture(&root);
    app.workspace_storage = None;
    for name in ["First session", "Second session", "Third session"] {
        app.open_terminal_tab();
        app.terminals.active.as_mut().unwrap().name = name.into();
    }
    let ids = app.agent_session_ids();
    let (a, b, c) = (ids[0], ids[1], ids[2]);
    app.activate_terminal_tab(a);
    assert_eq!(app.agent_session_ids(), [a, b, c]);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 25)).unwrap();
    let paint = |terminal: &mut ratatui::Terminal<ratatui::backend::TestBackend>, app: &mut App| {
        app.agent_hits.clear();
        terminal
            .draw(|f| draw_agent_sidebar(f, Rect::new(0, 0, 25, 25), app, workspace_palette()))
            .unwrap();
    };
    paint(&mut terminal, &mut app);
    let at = |app: &App, action: AgentAction| {
        app.agent_hits.iter().find(|(_, a)| *a == action).unwrap().0
    };
    let src = at(&app, AgentAction::Select(c));
    let dst = at(&app, AgentAction::Select(a));
    for (kind, r) in [
        (MouseEventKind::Down(MouseButton::Left), src),
        (MouseEventKind::Drag(MouseButton::Left), dst),
        (MouseEventKind::Up(MouseButton::Left), dst),
    ] {
        app.handle_mouse(MouseEvent {
            kind,
            column: r.x + 3,
            row: r.y,
            modifiers: KeyModifiers::NONE,
        });
    }
    assert_eq!(app.agent_session_ids(), [c, a, b]);
    paint(&mut terminal, &mut app);
    let r = at(&app, AgentAction::Select(a));
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: r.x + 3,
        row: r.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(
        matches!(app.session.context_menu.as_ref().unwrap().target, forge_ui::ContextTarget::AgentSession {id,group:false} if id == a)
    );
    app.apply_context_action(ContextAction::SessionGroup);
    app.submit_prompt(tools::PromptAction::SessionGroup(a), "Review".into());
    let review = app.terminals.group_id(&root, "Review").unwrap();
    paint(&mut terminal, &mut app);
    let src = at(&app, AgentAction::Select(b));
    let dst = at(&app, AgentAction::Group(review));
    for (kind, r) in [
        (MouseEventKind::Down(MouseButton::Left), src),
        (MouseEventKind::Drag(MouseButton::Left), dst),
        (MouseEventKind::Up(MouseButton::Left), dst),
    ] {
        app.handle_mouse(MouseEvent {
            kind,
            column: r.x + 3,
            row: r.y,
            modifiers: KeyModifiers::NONE,
        });
    }
    assert_eq!(
        app.terminals.get(b).unwrap().sidebar_group.as_deref(),
        Some("Review")
    );
    assert_eq!(app.agent_session_ids(), [c, a, b]);
    paint(&mut terminal, &mut app);
    let r = at(&app, AgentAction::Group(review));
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: r.x + 3,
        row: r.y,
        modifiers: KeyModifiers::NONE,
    });
    app.apply_context_action(ContextAction::RenameSessionGroup);
    app.submit_prompt(
        tools::PromptAction::RenameSessionGroup {
            root: root.clone(),
            id: review,
        },
        "Work".into(),
    );
    app.handle_agent_action(AgentAction::ToggleGroup(review));
    paint(&mut terminal, &mut app);
    assert!(app.terminals.collapsed(&root, "Work"));
    assert!(!app
        .agent_hits
        .iter()
        .any(|(_, action)| matches!(action, AgentAction::Select(id) if *id==a || *id==b)));
    let snapshot = app.terminals.snapshot_groups(false).remove(&root).unwrap();
    assert_eq!(
        snapshot
            .tabs
            .iter()
            .map(|t| t.label.as_str())
            .collect::<Vec<_>>(),
        ["Third session", "First session", "Second session"]
    );
    let snapshot: terminal_sessions::RestorableGroup =
        serde_json::from_str(&serde_json::to_string(&snapshot).unwrap()).unwrap();
    assert!(snapshot.collapsed_groups.contains("Work"));
    let mut restored = fixture(&root);
    restored.workspace_storage = None;
    restored.terminals.restore_descriptors(&root, snapshot);
    restored.switch_desktop(desktop::Desktop::Agent);
    // Restore in reverse order. Stable placement comes from the saved
    // descriptor, not from the new runtime id or activation order.
    for i in [2, 1, 0] {
        restored.apply_saved_terminal_action(root.clone(), ContextAction::RestoreTerminal(i));
    }
    let ids = restored.agent_session_ids();
    assert_eq!(ids.len(), 3);
    assert_eq!(
        ids.iter()
            .map(|id| restored
                .terminals
                .get(*id)
                .unwrap()
                .sidebar_group
                .as_deref())
            .collect::<Vec<_>>(),
        [None, Some("Work"), Some("Work")]
    );
    assert!(restored.terminals.collapsed(&root, "Work"));
    assert_eq!(
        ids.iter()
            .map(|id| restored.terminals.get(*id).unwrap().sidebar_rank.unwrap())
            .collect::<Vec<_>>(),
        [0, 1, 2]
    );
    restored.open_terminal_tab();
    assert_eq!(&restored.agent_session_ids()[..3], &ids);
}

#[tokio::test]
async fn exit_dialog_buttons_and_settings_row_are_consistent() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.config.confirm_exit = true;
    let quit = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    for confirm in [false, true] {
        app.handle_key(quit);
        terminal
            .draw(|f| draw_tools(f, Rect::new(5, 5, 78, 12), &mut app, workspace_palette()))
            .unwrap();
        let screen = text(terminal.backend().buffer());
        assert!(screen.contains("Exit Forge"), "{screen}");
        let panel = app.tools.panel.as_ref().unwrap();
        let button = if confirm {
            panel.form_submit
        } else {
            panel.form_cancel
        };
        assert!(button.width > 0);
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: button.x,
            row: button.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.session.should_quit, confirm);
        assert!(app.tools.panel.is_none());
    }
    app.session.should_quit = false;
    app.open_tools(tools::PanelKind::Settings);
    for value in [true, false] {
        app.config.confirm_exit = value;
        app.open_tools(tools::PanelKind::Settings);
        terminal
            .draw(|f| draw_settings(f, Rect::new(5, 2, 82, 25), &mut app, workspace_palette()))
            .unwrap();
        let screen = text(terminal.backend().buffer());
        assert!(screen.contains("Confirm exit"), "{screen}");
        let row = app
            .tools
            .panel
            .as_ref()
            .unwrap()
            .rows
            .iter()
            .find(|row| {
                matches!(
                    row.value,
                    tools::RowValue::Command(tools::Command::ToggleConfirmExit)
                )
            })
            .unwrap();
        assert_eq!(
            row.label,
            format!("Confirm exit [{}]", if value { "On" } else { "Off" })
        );
    }
}

#[tokio::test]
async fn shared_form_buttons_match_keyboard_submit_and_cancel() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("remove-me.txt"), "fixture").unwrap();
    let mut app = fixture(dir.path());
    let paint = |app: &mut App| {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 22)).unwrap();
        term.draw(|frame| draw_tools(frame, Rect::new(5, 5, 78, 12), app, workspace_palette()))
            .unwrap();
        term.backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
    };
    let click = |app: &mut App, target: Rect| {
        app.handle_tools_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: target.x + target.width / 2,
            row: target.y,
            modifiers: KeyModifiers::NONE,
        });
    };
    // Canceling a destructive confirmation must not invoke a job.
    let path = dir.path().join("remove-me.txt");
    app.tools.marks.files.insert(path.clone());
    app.run_command(tools::Command::Delete);
    let screen = paint(&mut app);
    assert!(
        screen.contains("Delete items") && screen.contains("Enter delete"),
        "{screen}"
    );
    assert!(screen.contains("Esc cancel"));
    let cancel = app.tools.panel.as_ref().unwrap().form_cancel;
    let submit = app.tools.panel.as_ref().unwrap().form_submit;
    assert!(cancel.width > 0 && submit.width > 0);
    click(&mut app, cancel);
    assert!(app.tools.pending_task.is_none());
    assert!(path.exists());
    assert!(app.tools.panel.is_none());

    // Prompt mouse Submit calls exactly the same validation as Enter.
    app.prompt(
        tools::PromptAction::OpenWorkspace,
        "Open workspace",
        String::new(),
        "Enter a directory path",
    );
    let screen = paint(&mut app);
    assert!(screen.contains("Path") && screen.contains("Enter open"));
    let prompt_submit = app.tools.panel.as_ref().unwrap().form_submit;
    click(&mut app, prompt_submit);
    assert!(app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .message
        .contains("required"));
    let screen = paint(&mut app);
    assert!(screen.contains("Directory path is required"));
    let prompt_cancel = app.tools.panel.as_ref().unwrap().form_cancel;
    click(&mut app, prompt_cancel);
    assert!(app.tools.panel.is_none());

    // The destructive action still requires an explicit confirmation,
    // and mouse Confirm runs exactly the same queued write as Enter.
    app.run_command(tools::Command::Delete);
    paint(&mut app);
    let confirmed = app.tools.panel.as_ref().unwrap().form_submit;
    click(&mut app, confirmed);
    assert!(
        app.tools.pending_task.is_some(),
        "mouse confirmation must start the normal checked write"
    );
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        while app.tools.pending_task.is_some() {
            app.poll_tools();
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("confirmed fixture deletion job timed out");
    assert!(
        !path.exists(),
        "the confirmed fixture deletion must finish: status {}, panel {:?}",
        app.session.status,
        app.tools.panel.as_ref().map(|p| p.detail.as_str())
    );
}

#[test]
fn rename_form_is_compact_with_focused_field_and_semantic_actions() {
    let file = std::path::PathBuf::from("old-name.rs");
    let mut panel = tools::Panel::new(
        tools::PanelKind::Prompt(tools::PromptAction::Rename(file)),
        "Rename",
    );
    panel.input = tui_input::Input::new("src/new-name.rs".into());
    panel.detail = "New path relative to workspace · no overwrite".into();
    let palette = workspace_palette();
    let size = dialog::DialogSize::tools(&panel, (112, 30));
    assert_eq!(size.width, 53);
    assert_eq!(size.height, 7);
    let area = Rect::new(
        (112 - size.width) / 2,
        (30 - size.height) / 2,
        size.width,
        size.height,
    );
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(112, 30)).unwrap();
    term.draw(|f| dialog::draw_form(f, area, &mut panel, palette, dialog::FormMode::Prompt))
        .unwrap();
    let display = term
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect::<String>();
    for label in [
        "Rename",
        "New path",
        "src/new-name.rs",
        "New path relative to workspace",
        "Esc cancel",
        "Enter rename",
    ] {
        assert!(display.contains(label), "missing {label}: {display}");
    }
    assert!(panel.form_cancel.width > 0 && panel.form_submit.width > 0);
    assert!(area.contains(ratatui::layout::Position::new(
        panel.form_submit.x,
        panel.form_submit.y
    )));
    let buf = term.backend().buffer();
    assert_eq!(
        buf[(panel.form_submit.x + 1, panel.form_submit.y)].fg,
        palette.accent
    );
    assert_eq!(
        buf[(panel.form_cancel.x + 1, panel.form_cancel.y)].fg,
        palette.accent
    );
    assert_eq!(
        buf[(area.x + 2, area.y + 3)].symbol(),
        "›",
        "keyboard focus is a caret, not a second bordered text field"
    );
    assert_eq!(
        buf[(area.x + 4, area.y + 3)].bg,
        palette.bg,
        "native TUI forms should not simulate filled web inputs"
    );
}

#[test]
fn form_variants_share_layout_and_have_specific_primary_labels() {
    for (kind, title, action) in [
        (
            tools::PanelKind::Prompt(tools::PromptAction::NewFile),
            "New file",
            "Enter create",
        ),
        (
            tools::PanelKind::Prompt(tools::PromptAction::OpenWorkspace),
            "Open workspace",
            "Enter open",
        ),
    ] {
        let mut panel = tools::Panel::new(kind, title);
        panel.detail = "Path relative to workspace".into();
        let size = dialog::DialogSize::tools(&panel, (72, 24));
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(72, 24)).unwrap();
        term.draw(|f| {
            dialog::draw_form(
                f,
                Rect::new(3, 3, size.width, size.height),
                &mut panel,
                workspace_palette(),
                dialog::FormMode::Prompt,
            )
        })
        .unwrap();
        let display = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect::<String>();
        assert!(display.contains(action));
    }
}

#[test]
fn form_dialog_narrow_and_long_instructions_preserve_button_bounds() {
    let mut panel = tools::Panel::new(
        tools::PanelKind::Prompt(tools::PromptAction::OpenWorkspace),
        "Open workspace",
    );
    panel.detail = "长说明，输入路径后确认。".repeat(30);
    for (w, h) in [(100, 30), (45, 15), (25, 8), (8, 3)] {
        let size = dialog::DialogSize::tools(&panel, (w, h));
        assert!(size.width <= w && size.height <= h);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        let area = Rect::new(
            (w - size.width) / 2,
            (h - size.height) / 2,
            size.width,
            size.height,
        );
        terminal
            .draw(|frame| {
                dialog::draw_form(
                    frame,
                    area,
                    &mut panel,
                    workspace_palette(),
                    dialog::FormMode::Prompt,
                )
            })
            .unwrap();
        if panel.form_submit.width > 0 {
            assert!(area.contains(ratatui::layout::Position::new(
                panel.form_submit.x,
                panel.form_submit.y
            )));
            assert!(area.contains(ratatui::layout::Position::new(
                panel.form_cancel.x,
                panel.form_cancel.y
            )));
        }
    }
}

#[tokio::test]
async fn compact_commands_and_narrow_tab_hint() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.open_tools(tools::PanelKind::Commands);
    let panel = app.tools.panel.as_mut().unwrap();
    panel.input = tui_input::Input::new("stage".into());
    let buffer = render_frames(element!(Workspace(initial: Some(app))), 120, 30, 3);
    let lines: Vec<String> = (0..30)
        .map(|row| {
            (0..120)
                .map(|x| buffer[(x, row)].symbol())
                .collect::<String>()
        })
        .collect();
    let title = lines
        .iter()
        .position(|line| line.contains("Commands"))
        .unwrap();
    assert!(
        title > 5,
        "command palette should be compact: title at row {title}"
    );

    let app = fixture(dir.path());
    let buffer = render_frames(element!(Workspace(initial: Some(app))), 75, 24, 3);
    let footer: String = (0..75).map(|x| buffer[(x, 23)].symbol()).collect();
    assert!(
        footer.contains("Tab") && footer.contains("Preview"),
        "{footer}"
    );
}

#[tokio::test]
async fn command_modal_surface_is_elevated_in_every_theme() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.open_tools(tools::PanelKind::Commands);
    let area = Rect::new(5, 2, 70, 18);
    for name in [
        "current",
        "vscode-dark",
        "vscode-black",
        "github-dark",
        "nord",
    ] {
        let p = theme_palette(Some(name));
        let modal = dialog::modal_palette(p);
        assert_ne!(modal.bg, p.bg, "{name}");
        assert_ne!(modal.border, p.border, "{name}");
        if let (Color::Rgb(r, g, b), Color::Rgb(mr, mg, mb)) = (p.bg, modal.bg) {
            assert!(
                mr >= r.saturating_add(20)
                    && mg >= g.saturating_add(20)
                    && mb >= b.saturating_add(20),
                "{name}"
            );
        }
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 24)).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(
                    Block::default().style(Style::default().bg(p.bg)),
                    frame.area(),
                );
                draw_tools(frame, area, &mut app, p);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(area.x - 1, area.y + 1)].bg, p.bg);
        assert_eq!(buffer[(area.x + 1, area.y + 1)].bg, modal.bg);
        assert_eq!(buffer[(area.x, area.y + 1)].fg, modal.border);
    }
}

#[tokio::test]
async fn padded_command_list_uses_rendered_mouse_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    let mut panel = tools::Panel::new(tools::PanelKind::Commands, "View");
    panel.rows = (0..20)
        .map(|i| tools::ToolRow {
            label: format!("View command {i}"),
            value: tools::RowValue::Command(tools::Command::ToggleInlineBlame),
        })
        .collect();
    app.tools.panel = Some(panel);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 26)).unwrap();
    let area = Rect::new(5, 2, 80, 20);
    terminal
        .draw(|frame| draw_tools(frame, area, &mut app, Palette::default()))
        .unwrap();
    let list = app.tools.panel.as_ref().unwrap().list_area;
    assert_eq!(list.x, area.x + 3);
    assert_eq!(list.right(), area.right() - 3);
    assert!(list.y > area.y + 1);
    assert!(list.bottom() < area.bottom() - 1);
    assert!(list.height > 2);
    let click = |app: &mut App, column, row| {
        app.handle_tools_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        });
    };
    click(&mut app, list.x - 1, list.y + 1);
    assert_eq!(app.tools.panel.as_ref().unwrap().selected, 0);
    click(&mut app, list.x, list.y + 1);
    assert_eq!(app.tools.panel.as_ref().unwrap().selected, 1);
    app.handle_tools_mouse(MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: list.x,
        row: list.y,
        modifiers: KeyModifiers::NONE,
    });
    let offset = app.tools.panel.as_ref().unwrap().list_offset;
    assert!(offset > 0);
    terminal
        .draw(|frame| draw_tools(frame, area, &mut app, Palette::default()))
        .unwrap();
    assert_eq!(app.tools.panel.as_ref().unwrap().list_offset, offset);
    click(&mut app, list.x, list.y);
    assert_eq!(app.tools.panel.as_ref().unwrap().selected, offset);
}

#[tokio::test]
async fn collapsing_sidebar_expands_preview_without_removing_activity_bar() {
    let dir = tempfile::tempdir().unwrap();
    let visible = fixture(dir.path());
    let mut collapsed = fixture(dir.path());
    collapsed.set_sidebar_visible(false);
    let visible_buffer = render_frames(element!(Workspace(initial: Some(visible))), 120, 30, 3);
    let collapsed_buffer = render_frames(element!(Workspace(initial: Some(collapsed))), 120, 30, 3);
    let line = |buffer: &ratatui::buffer::Buffer, y: usize| {
        let width = usize::from(buffer.area.width);
        visible_text(&buffer.content()[y * width..(y + 1) * width])
    };
    assert!(line(&visible_buffer, 1).contains("EXPLORER"));
    assert!(!line(&collapsed_buffer, 1).contains("EXPLORER"));
    assert!(line(&visible_buffer, 1)
        .replace(" ", "")
        .contains("中文文件.rs"));
    assert!(line(&collapsed_buffer, 1)
        .replace(" ", "")
        .contains("中文文件.rs"));
    let before = line(&visible_buffer, 2);
    let after = line(&collapsed_buffer, 2);
    assert!(!before.contains("Preview") && !after.contains("Preview"));
    let before_path = before.replace(" ", "");
    let after_path = after.replace(" ", "");
    assert!(before_path.contains("中文文件.rs") && after_path.contains("中文文件.rs"));
    let before_start = before.rfind('中').unwrap();
    let after_start = after.rfind('中').unwrap();
    assert!(
        after_start + 20 < before_start,
        "Document path should reclaim Sidebar columns: {before:?} => {after:?}"
    );
    assert_eq!(
        collapsed_buffer[(2, 2)].symbol(),
        forge_ui::Icons::activity(forge_ui::ActivityIcon::Files),
        "Activity Bar must remain"
    );
}

#[tokio::test]
async fn sidebar_drag_and_toggle_preserve_files_and_git_scroll_state() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.files.scroll = 7;
    app.scm.scroll_scm = 4;
    app.layout_state.geometry.activity = Rect::new(0, 1, 4, 23);
    app.layout_state.geometry.sidebar_divider = Rect::new(34, 1, 1, 23);
    app.layout_state.geometry.window = Rect::new(0, 0, 120, 30);
    let mouse = |kind, column| MouseEvent {
        kind,
        column,
        row: 10,
        modifiers: KeyModifiers::NONE,
    };
    app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 34));
    assert!(app.layout_state.splitter.dragging(SplitterAxis::Vertical));
    app.handle_mouse(mouse(MouseEventKind::Drag(MouseButton::Left), 44));
    assert_eq!(app.layout_state.sidebar_width(), 40);
    app.handle_mouse(mouse(MouseEventKind::Up(MouseButton::Left), 44));
    assert!(!app.layout_state.splitter.dragging(SplitterAxis::Vertical));
    app.handle_key(KeyEvent::new(
        KeyCode::Left,
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    assert_eq!(app.layout_state.sidebar_width(), 38);
    app.handle_key(KeyEvent::new(
        KeyCode::Right,
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    assert_eq!(app.layout_state.sidebar_width(), 40);
    app.set_sidebar_visible(false);
    assert_eq!(app.session.focus, PaneFocus::Preview);
    assert!(footer_shortcuts(&app, 120)
        .iter()
        .any(|s| s.key == "Ctrl+B"));
    assert_eq!(app.files.scroll, 7);
    assert_eq!(app.scm.scroll_scm, 4);
    app.set_sidebar_visible(true);
    assert_eq!(app.layout_state.sidebar_width(), 40);
    assert_eq!(app.files.scroll, 7);
    assert_eq!(app.scm.scroll_scm, 4);
    // A collapsed panel must not capture Tab focus or keyboard scrolling.
    app.set_sidebar_visible(false);
    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    assert_eq!(app.session.focus, PaneFocus::Preview);
}

#[tokio::test]
async fn desktop_switch_invalidates_rendered_hits_but_keeps_notifications() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    let window = Rect::new(0, 0, 90, 22);
    app.layout_state.geometry.window = window;
    app.notify(forge_ui::ToastLevel::Error, "Sync failed", "Retry");
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 22)).unwrap();
    terminal
        .draw(|frame| {
            app.commit_file_links.draw_text(
                frame,
                Rect::new(1, 1, 5, 1),
                0,
                "a.txt",
                Style::default(),
                Style::default(),
            );
            app.session
                .toasts
                .draw(frame, window, &bridge_theme(workspace_palette()));
        })
        .unwrap();
    let point = (0..window.height)
        .flat_map(|y| (0..window.width).map(move |x| ratatui::layout::Position::new(x, y)))
        .find(|&p| app.session.toasts.action_at(p).is_some())
        .expect("notification was painted");
    assert_eq!(app.commit_file_links.action_at(1, 1), Some(0));
    app.change_desktop(desktop::Desktop::Agent);
    assert_eq!(app.layout_state.geometry.window, window);
    assert!(!app.session.toasts.is_empty());
    assert!(app.session.toasts.action_at(point).is_none());
    assert_eq!(app.commit_file_links.action_at(1, 1), None);
}

#[tokio::test]
async fn sidebar_header_collapse_button_uses_the_same_hit_region_as_hover() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 22)).unwrap();
    terminal
        .draw(|frame| {
            activity_bar::draw_sidebar_heading(
                frame,
                Rect::new(5, 1, 30, 19),
                &mut app,
                workspace_palette(),
            );
            // Painting another pane must not discard the heading's controls.
            activity_bar::draw_activity_bar(
                frame,
                Rect::new(0, 1, 5, 19),
                &mut app,
                workspace_palette(),
            );
        })
        .unwrap();
    let collapse = app.layout_state.geometry.sidebar_toggle;
    assert_eq!(
        app.activity_hits.action_at(collapse.x, collapse.y),
        Some(ActivityAction::Collapse)
    );
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: collapse.x,
        row: collapse.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(
        app.layout_state.sidebar_visible(),
        "press alone does not navigate"
    );
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: collapse.x,
        row: collapse.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(!app.layout_state.sidebar_visible());
    assert_eq!(app.session.focus, PaneFocus::Preview);
}

#[tokio::test]
async fn activity_bar_hover_and_search_settings_are_separate_from_terminal_pty() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 22)).unwrap();
    let paint = |app: &mut App, term: &mut ratatui::Terminal<ratatui::backend::TestBackend>| {
        app.reset_rendered_hits(Rect::default());
        term.draw(|frame| {
            activity_bar::draw_activity_bar(frame, Rect::new(0, 1, 5, 19), app, workspace_palette())
        })
        .unwrap();
    };
    let moved = |app: &mut App, rect: Rect| {
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Moved,
            column: rect.x,
            row: rect.y,
            modifiers: KeyModifiers::NONE,
        })
    };
    let click = |app: &mut App, rect: Rect| {
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rect.x,
            row: rect.y,
            modifiers: KeyModifiers::NONE,
        });
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: rect.x,
            row: rect.y,
            modifiers: KeyModifiers::NONE,
        });
    };
    paint(&mut app, &mut terminal);
    let git = app.layout_state.geometry.git_tab;
    let search = app.layout_state.geometry.search_tab;
    let settings = app.layout_state.geometry.settings_tab;
    let terminal_icon = app.layout_state.geometry.terminal_activity;
    moved(&mut app, git);
    paint(&mut app, &mut terminal);
    assert_eq!(
        terminal.backend().buffer()[(git.x, git.y)].bg,
        workspace_palette().selection
    );
    assert!(!app.in_git_sidebar(), "hover does not switch activity");
    moved(&mut app, Rect::new(50, 0, 1, 1));
    paint(&mut app, &mut terminal);
    assert_eq!(
        terminal.backend().buffer()[(git.x, git.y)].bg,
        workspace_palette().bg
    );
    click(&mut app, search);
    assert!(app
        .tools
        .panel
        .as_ref()
        .is_some_and(|p| matches!(p.kind, tools::PanelKind::Content)));
    app.tools.panel = None;
    click(&mut app, settings);
    assert!(app
        .tools
        .panel
        .as_ref()
        .is_some_and(|p| matches!(p.kind, tools::PanelKind::Settings)));
    app.tools.panel = None;
    click(&mut app, terminal_icon);
    let session_id = app.terminals.active.as_ref().expect("terminal opened").id;
    assert!(app.terminals.active.as_ref().unwrap().is_visible());
    assert!(app.agent_desktop());
    app.switch_desktop(crate::desktop::Desktop::Files);
    assert!(!app.terminals.active.as_ref().unwrap().is_visible());
    assert_eq!(
        app.terminals.active.as_ref().unwrap().id,
        session_id,
        "terminal must not restart when hidden"
    );
}

#[tokio::test]
async fn activity_bar_switches_and_collapses_sidebar_without_losing_shortcuts() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 20)).unwrap();
    let draw = |app: &mut App, terminal: &mut ratatui::Terminal<ratatui::backend::TestBackend>| {
        app.reset_rendered_hits(Rect::default());
        terminal
            .draw(|frame| {
                activity_bar::draw_activity_bar(
                    frame,
                    Rect::new(0, 1, 5, 16),
                    app,
                    workspace_palette(),
                );
            })
            .unwrap();
    };
    let click = |app: &mut App, rect: Rect| {
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rect.x,
            row: rect.y,
            modifiers: KeyModifiers::NONE,
        });
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: rect.x,
            row: rect.y,
            modifiers: KeyModifiers::NONE,
        });
    };
    draw(&mut app, &mut terminal);
    let files = app.layout_state.geometry.files_tab;
    let git = app.layout_state.geometry.git_tab;
    assert_eq!(
        terminal.backend().buffer()[(files.x, files.y)].bg,
        workspace_palette().selection
    );
    click(&mut app, git);
    assert!(app.in_git_sidebar());
    assert!(app.layout_state.sidebar_visible());
    draw(&mut app, &mut terminal);
    assert_eq!(
        terminal.backend().buffer()[(git.x, git.y)].bg,
        workspace_palette().selection
    );
    click(&mut app, git); // clicking active entry collapses Sidebar
    assert!(!app.layout_state.sidebar_visible());
    assert_eq!(app.session.focus, PaneFocus::Preview);
    app.handle_key(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE));
    assert!(app.layout_state.sidebar_visible());
    assert!(app.in_git_sidebar());
    app.handle_key(KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE));
    assert!(!app.in_git_sidebar());
    assert!(app.layout_state.sidebar_visible());
    app.handle_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL));
    assert!(!app.layout_state.sidebar_visible());
    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    assert_eq!(app.session.focus, PaneFocus::Preview);
    app.handle_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL));
    assert!(app.layout_state.sidebar_visible());
    assert!(app
        .context_shortcuts()
        .iter()
        .all(|s| s.key != "s" && s.key != "u"));
}

#[tokio::test]
async fn commit_modal_and_context_menu_render_under_input_layers() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.session.commit_open = true;
    let screen = text(&render_frames(
        element!(Workspace(initial: Some(app))),
        100,
        25,
        3,
    ));
    assert!(
        screen.contains("STAGED") && screen.contains("SUBJECT") && screen.contains("review"),
        "{screen}"
    );
    let mut app = fixture(dir.path());
    app.open_file_context_menu(0, 5, 5);
    let screen = text(&render_frames(
        element!(Workspace(initial: Some(app))),
        100,
        25,
        3,
    ));
    assert!(screen.contains("Copy path"), "{screen}");
    for (width, height) in [(1, 1), (12, 5)] {
        let mut app = fixture(dir.path());
        app.open_file_context_menu(0, 50, 50);
        let _ = render_frames(element!(Workspace(initial: Some(app))), width, height, 3);
    }
}

#[tokio::test]
async fn command_and_confirmation_dialogs_render_including_tiny_windows() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.open_tools(tools::PanelKind::Commands);
    let screen = text(&render_frames(
        element!(Workspace(initial: Some(app))),
        100,
        30,
        3,
    ));
    assert!(screen.contains("Commands"), "{screen}");
    assert!(screen.contains("Find file"), "{screen}");
    for (width, height) in [(1, 1), (12, 5), (40, 10), (80, 24)] {
        let mut app = fixture(dir.path());
        app.open_tools(tools::PanelKind::Commands);
        let panel = app.tools.panel.as_mut().unwrap();
        panel.input = tui_input::Input::new("中文中文中文中文中文中文".into());
        let _ = render_frames(element!(Workspace(initial: Some(app))), width, height, 3);
        let mut app = fixture(dir.path());
        app.run_command(tools::Command::Delete);
        let _ = render_frames(element!(Workspace(initial: Some(app))), width, height, 3);
    }
}

#[tokio::test]
async fn footer_names_file_folder_and_hunk_actions_even_in_narrow_windows() {
    let dir = tempfile::tempdir().unwrap();
    for (side, focus, folder, expected) in [
        (DiffSide::Unstaged, PaneFocus::List, false, "Stage file"),
        (DiffSide::Staged, PaneFocus::List, false, "Unstage file"),
        (DiffSide::Unstaged, PaneFocus::List, true, "Stage folder"),
        (DiffSide::Staged, PaneFocus::List, true, "Unstage folder"),
        (DiffSide::Unstaged, PaneFocus::Preview, false, "Stage hunk"),
        (DiffSide::Staged, PaneFocus::Preview, false, "Unstage hunk"),
    ] {
        for width in [32, 45, 80, 120] {
            let mut app = fixture(dir.path());
            app.session.status.clear();
            app.session.activity = ActivityTab::Git;
            app.session.focus = focus;
            let mut snapshot = StatusSnapshot::new(dir.path().to_owned());
            let path = if folder {
                "folder/中文文件.rs"
            } else {
                "中文文件.rs"
            };
            snapshot.push_change(path, forge_model::GitStatus::Modified, side);
            app.scm.set_status(Some(snapshot));
            app.scm.scm_selected = if folder {
                app.scm_rows()
                    .iter()
                    .position(
                        |r| matches!(r, ScmRow::Folder { column, .. } if column.side() == side),
                    )
                    .unwrap()
            } else {
                app.scm_rows()
                    .iter()
                    .position(
                        |r| matches!(r, ScmRow::Change { column, .. } if column.side() == side),
                    )
                    .expect("test must focus an actionable change row")
            };
            app.preview_state.preview_mode = PreviewMode::Diff;
            app.preview_state.hunk_index = Some(0);
            app.set_file_diff(FileDiff {
                full_new_lines: None,
                repo_root: dir.path().to_owned(),
                path: "中文文件.rs".into(),
                side,
                lines: vec![forge_model::DiffLine {
                    kind: forge_model::DiffLineKind::Header,
                    text: "@@ -1 +1 @@".into(),
                }],
            });
            // Draw just the footer: running Workspace's async refresh
            // would replace the synthetic Git snapshot before the assertion.
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 3)).unwrap();
            terminal
                .draw(|frame| {
                    footer::draw_workspace_footer(
                        frame,
                        Rect::new(0, 0, width, 3),
                        &app,
                        workspace_palette(),
                    );
                })
                .unwrap();
            let footer: String = (0..width)
                .map(|x| terminal.backend().buffer()[(x, 2)].symbol())
                .collect();
            assert!(
                footer.contains(expected) && (width < 100 || footer.contains("F5 Help")),
                "{width}: {footer}"
            );
            assert!(!footer.contains("s/u") && !footer.contains("sync"));
        }
    }
}

#[tokio::test]
async fn help_wraps_and_renders_at_small_sizes_without_changing_focus() {
    let dir = tempfile::tempdir().unwrap();
    for (width, height) in [(120, 35), (45, 12), (20, 5), (1, 1)] {
        let mut app = fixture(dir.path());
        app.session.help_open = true;
        app.session.focus = PaneFocus::Preview;
        let buffer = render_frames(element!(Workspace(initial: Some(app))), width, height, 3);
        if width >= 45 {
            assert!(text(&buffer).contains("QUICK START"));
        }
    }
    assert!(wrap_help(30).len() > wrap_help(100).len());
    let mut app = fixture(dir.path());
    app.session.help_open = true;
    app.session.help_reference = true;
    let reference = render_frames(element!(Workspace(initial: Some(app))), 95, 28, 3);
    assert!(text(&reference).contains("REFERENCE"));
    assert!(text(&reference).contains("Stage:"));
}

#[tokio::test]
async fn workspace_header_uses_project_name_and_hides_git_counts_in_agent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project-alpha");
    std::fs::create_dir(&root).unwrap();
    let mut app = fixture(&root);
    let mut snapshot = StatusSnapshot::new(root.clone());
    snapshot.push_change("a.rs", forge_model::GitStatus::Modified, DiffSide::Unstaged);
    snapshot.finish();
    app.scm.set_status(Some(snapshot));
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 2)).unwrap();
    for agent in [false, true] {
        if agent {
            app.change_desktop(desktop::Desktop::Agent);
        }
        terminal
            .draw(|f| {
                draw_workspace_header(f, Rect::new(0, 0, 120, 1), &mut app, workspace_palette())
            })
            .unwrap();
        let line = (0..120)
            .map(|x| terminal.backend().buffer()[(x, 0)].symbol())
            .collect::<String>();
        assert!(line.contains("project-alpha"), "{line}");
        assert_eq!(line.contains("1 changed"), !agent, "{line}");
        assert_eq!(line.contains("0 staged"), !agent, "{line}");
        assert!(line.contains("Files") && line.contains("Agent"), "{line}");
    }
}

#[tokio::test]
async fn git_marks_count_each_side() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    let path = "中文文件.rs";
    let mut snapshot = StatusSnapshot::new(dir.path().to_owned());
    snapshot.push_change(path, forge_model::GitStatus::Modified, DiffSide::Unstaged);
    snapshot.push_change(path, forge_model::GitStatus::Modified, DiffSide::Staged);
    snapshot.finish();
    app.scm.set_status(Some(snapshot));
    app.session.activity = ActivityTab::Git;
    app.session.focus = PaneFocus::List;
    app.scm.scm_selected = 1;
    for side in [DiffSide::Unstaged, DiffSide::Staged] {
        app.tools.marks.git.insert(crate::tools::GitMark {
            path: dir.path().join(path),
            side,
        });
    }
    assert_eq!(app.tools.marks.len(), 2);
    let buffer = render_frames(element!(Workspace(initial: Some(app))), 110, 30, 3);
    let screen = text(&buffer);
    assert!(screen.contains("CHANGES (1)"), "{screen}");
    assert!(screen.contains("STAGED (1)"), "{screen}");
    assert_eq!(
        buffer
            .content()
            .iter()
            .filter(|cell| cell.symbol() == "●")
            .count(),
        2
    );
}

#[tokio::test]
async fn stale_preview_is_rejected_and_modes_keep_file_selection() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.apply_preview_result(
        dir.path().join("中文文件.rs"),
        Ok(Ok(Preview::error(dir.path().join("old.rs"), "stale"))),
    );
    assert_eq!(
        app.preview_state.preview.as_ref().unwrap().path,
        dir.path().join("中文文件.rs")
    );
    app.enter_git_sidebar();
    app.leave_git_sidebar();
    assert_eq!(app.files.selected, 0);
    assert_eq!(app.selected_entry().unwrap().name, "中文文件.rs");
}

#[tokio::test]
async fn scrollbar_thumb_highlights_only_hovered_or_captured_lane() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    let palette = theme_palette(Some("vscode-dark"));
    let lane = Rect::new(29, 2, 1, 20);
    let other = Rect::new(99, 2, 1, 20);
    let thumb = |app: &App| scrollbar_thumb(app, palette, lane, ScrollbarTarget::Sidebar);
    let motion = |column, row| MouseEvent {
        kind: MouseEventKind::Moved,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    assert_eq!(thumb(&app), palette.fg_dim);
    app.handle_mouse(motion(29, 4));
    assert_eq!(thumb(&app), palette.fg);
    assert_eq!(
        scrollbar_thumb(&app, palette, other, ScrollbarTarget::Preview),
        palette.fg_dim
    );
    app.handle_mouse(motion(30, 4));
    assert_eq!(thumb(&app), palette.fg_dim);
    let drag = VerticalScrollbar::new(lane, 0, 100)
        .begin_drag(29, 2)
        .unwrap();
    app.scrollbar_drag = Some((ScrollbarTarget::Sidebar, drag));
    assert_eq!(thumb(&app), palette.fg);
    app.scrollbar_drag = None;
    assert_eq!(thumb(&app), palette.fg_dim);
}

#[test]
fn git_sidebar_regions_are_disjoint_and_history_title_stays_visible() {
    for height in 1..40 {
        let area = Rect::new(4, 2, 30, height);
        let (top, divider, title, body) = git_sidebar_regions(area, true, true, 60);
        assert_eq!(
            top.height + divider.height + title.height + body.height,
            height
        );
        assert_eq!(title.height, 1);
        assert_eq!(top.bottom() + divider.height, title.y);
        assert_eq!(title.bottom(), body.y);
        assert_eq!(body.bottom(), area.bottom());
        let (collapsed, divider, title, body) = git_sidebar_regions(area, true, false, 60);
        assert_eq!(collapsed.height, height - 1);
        assert_eq!(title.bottom(), area.bottom());
        assert_eq!(divider.height, 0);
        assert_eq!(body.height, 0);
    }
    let area = Rect::new(4, 2, 30, 30);
    assert!(
        git_sidebar_regions(area, true, true, 70).0.height
            > git_sidebar_regions(area, true, true, 30).0.height
    );
}

#[tokio::test]
async fn git_history_is_visible_below_long_changes_and_scrolls_independently() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    let mut snapshot = StatusSnapshot::new(dir.path().to_owned());
    for i in 0..80 {
        snapshot.push_change(
            format!("change-{i:03}.rs"),
            forge_model::GitStatus::Modified,
            DiffSide::Unstaged,
        );
    }
    snapshot.finish();
    app.scm.set_status(Some(snapshot));
    app.session.activity = ActivityTab::Git;
    app.history.set_expanded(true);
    app.history.seed(
        (0..40)
            .map(|i| forge_git::GraphCommit {
                id: format!("{i:040x}"),
                short: format!("{i:07x}"),
                parents: Vec::new(),
                refs: Vec::new(),
                author: "test".into(),
                time: 1_700_000_000,
                subject: format!("commit-{i:03}"),
            })
            .collect(),
    );
    app.scm.follow_selection = false;
    app.scm.scroll_scm = 20;
    app.scm.history_scroll = 15;
    let screen = text(&render_frames(
        element!(Workspace(initial: Some(app))),
        140,
        32,
        3,
    ));
    assert!(screen.contains("HISTORY (40)"), "{screen}");
    assert!(screen.contains("commit-015"), "{screen}");
    assert!(!screen.contains("commit-000"), "{screen}");
    assert!(
        screen.contains("change-019.rs") || screen.contains("change-020.rs"),
        "{screen}"
    );
}

#[tokio::test]
async fn path_picker_mouse_selects_and_opens_without_shortcuts() {
    let dir = tempfile::tempdir().unwrap();
    let child = dir.path().join("project");
    std::fs::create_dir(&child).unwrap();
    let mut app = fixture(dir.path());
    let original = app.files.root().to_path_buf();
    let canonical_child = child.canonicalize().unwrap();
    app.open_tools(tools::PanelKind::Workspaces);
    app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(tools::PanelKind::PathPicker(_))
    ));
    // Wait for the actual asynchronous directory read rather than assuming
    // CI can complete its filesystem job in a fixed one-second interval.
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        while app
            .tools
            .panel
            .as_ref()
            .is_some_and(|p| p.message == "Loading folders…")
        {
            app.poll_tools();
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("workspace picker directory read timed out");
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 25)).unwrap();
    let paint = |term: &mut ratatui::Terminal<ratatui::backend::TestBackend>, app: &mut App| {
        term.draw(|f| draw_tools(f, Rect::new(4, 3, 82, 19), app, workspace_palette()))
            .unwrap();
    };
    let click = |app: &mut App, rect: Rect| {
        app.handle_tools_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rect.x,
            row: rect.y,
            modifiers: KeyModifiers::NONE,
        });
    };
    paint(&mut term, &mut app);
    let p = app.tools.panel.as_ref().unwrap();
    let index = p
        .rows
        .iter()
        // Native path spellings can differ on Windows (verbatim prefixes,
        // short names). Match the real fixture directory, not its spelling.
        .position(|r| {
            matches!(&r.value, tools::RowValue::BrowsePath(path)
                if path.canonicalize().ok().as_ref() == Some(&canonical_child))
        })
        .unwrap_or_else(|| {
            panic!(
                "picker did not list {:?}: message {:?}, rows {:?}",
                canonical_child,
                p.message,
                p.rows.iter().map(|r| r.label.as_str()).collect::<Vec<_>>()
            )
        });
    let row = Rect::new(p.list_area.x, p.list_area.y + index as u16, 1, 1);
    click(&mut app, row);
    assert_eq!(app.files.root(), original);
    assert_eq!(
        App::picker_target(app.tools.panel.as_ref().unwrap())
            .and_then(|path| path.canonicalize().ok()),
        Some(canonical_child.clone())
    );
    paint(&mut term, &mut app);
    let open = app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .picker_hits
        .iter()
        .find(|(_, a)| matches!(a, tools::PickerAction::Open))
        .unwrap()
        .0;
    click(&mut app, open);
    assert!(app.tools.panel.is_none());
    assert_eq!(app.files.root(), canonical_child);
}

#[tokio::test]
async fn path_picker_never_paints_outside_its_modal() {
    let dir = tempfile::tempdir().unwrap();
    for index in 0..28 {
        std::fs::create_dir(dir.path().join(format!("项目-{index:02}"))).unwrap();
    }
    let mut app = fixture(dir.path());
    app.open_tools(tools::PanelKind::Workspaces);
    app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    for _ in 0..100 {
        app.poll_tools();
        if app.tools.panel.as_ref().is_some_and(|p| p.rows.len() == 28) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(app.tools.panel.as_ref().unwrap().rows.len(), 28);
    let bounds = Rect::new(0, 0, 158, 47);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(
        bounds.width,
        bounds.height,
    ))
    .unwrap();
    let backdrop = Style::default().fg(Color::Green).bg(Color::Blue);
    let sentinel = "x".repeat(bounds.width as usize);
    let mut expected = ratatui::buffer::Buffer::empty(bounds);
    for y in 0..bounds.height {
        expected.set_stringn(0, y, &sentinel, bounds.width as usize, backdrop);
    }
    for area in [
        Rect::new(38, 12, 82, 24),
        Rect::new(38, 15, 82, 19),
        Rect::new(50, 16, 45, 16),
        Rect::new(60, 17, 24, 10),
    ] {
        for step in 0..5 {
            app.handle_tools_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
            app.scrollbar_pointer = Some(ratatui::layout::Position::new(
                if step % 2 == 0 { area.x + 2 } else { 2 },
                area.y + 2,
            ));
            term.draw(|frame| {
                for y in 0..bounds.height {
                    frame.buffer_mut().set_stringn(
                        0,
                        y,
                        &sentinel,
                        bounds.width as usize,
                        backdrop,
                    );
                }
                draw_tools(frame, area, &mut app, workspace_palette());
            })
            .unwrap();
            let actual = term.backend().buffer();
            for y in 0..bounds.height {
                for x in 0..bounds.width {
                    if !area.contains(ratatui::layout::Position::new(x, y)) {
                        assert_eq!(
                            actual[(x, y)],
                            expected[(x, y)],
                            "modal {area:?} changed cell {x},{y}, step {step}"
                        );
                    }
                }
            }
        }
    }
}

#[tokio::test]
async fn workspaces_dialog_renders_compact_structured_rows_without_duplicate_hints() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("forge-demo");
    std::fs::create_dir(&project).unwrap();
    let mut app = fixture(&project);
    app.open_tools(tools::PanelKind::Workspaces);
    let size = dialog::DialogSize::tools(app.tools.panel.as_ref().unwrap(), (120, 32));
    assert_eq!(size.width, 76);
    assert_eq!(size.height, 7);

    let area = Rect::new(10, 4, size.width, size.height);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 32)).unwrap();
    term.draw(|f| draw_tools(f, area, &mut app, workspace_palette()))
        .unwrap();
    let buf = term.backend().buffer();
    assert_eq!(buf[(area.x, area.y)].symbol(), "╭");
    assert_eq!(buf[(area.right() - 1, area.y)].symbol(), "╮");
    assert_eq!(buf[(area.x, area.bottom() - 1)].symbol(), "╰");
    assert_eq!(buf[(area.right() - 1, area.bottom() - 1)].symbol(), "╯");
    // Hairline divider immediately beneath the filter bar (no empty gap rows).
    assert_eq!(buf[(area.x + 1, area.y + 2)].symbol(), "─");

    let screen: String = buf.content().iter().map(|cell| cell.symbol()).collect();
    assert!(screen.contains("Workspaces"), "{screen}");
    assert!(screen.contains("Filter workspaces…"), "{screen}");
    assert!(screen.contains("1 recent"), "{screen}");
    assert!(screen.contains("+ Open Folder…"), "{screen}");
    assert!(screen.contains("forge-demo"), "{screen}");
    assert!(screen.contains("current"), "{screen}");
    assert!(screen.contains("Browse"), "{screen}");
    assert!(
        !screen.contains("Enter open/switch"),
        "must not duplicate inner detail hint: {screen}"
    );

    // Clicking the workspace row selects it via panel.list_area.
    let list_area = app.tools.panel.as_ref().unwrap().list_area;
    assert_eq!(list_area.y, area.y + 3);
    assert_eq!(list_area.height, 2);
    app.handle_tools_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: list_area.x + 2,
        row: list_area.y + 1,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.tools.panel.as_ref().unwrap().selected, 1);

    // Non-matching filter shows empty-state notice below Open Folder….
    for ch in "zzzz-no-match".chars() {
        app.handle_tools_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
    }
    term.draw(|f| draw_tools(f, area, &mut app, workspace_palette()))
        .unwrap();
    let filtered: String = term
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(
        filtered.contains("No matching recent workspaces"),
        "{filtered}"
    );
}

#[tokio::test]
async fn workspaces_dialog_never_paints_outside_its_modal_across_sizes() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.config.recent_workspaces = (0..18)
        .map(|i| {
            dir.path()
                .join(format!("很长的工作区目录-{i:02}/nested/subproject-{i:02}"))
        })
        .collect();
    app.open_tools(tools::PanelKind::Workspaces);

    let bounds = Rect::new(0, 0, 110, 30);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(
        bounds.width,
        bounds.height,
    ))
    .unwrap();
    let backdrop = Style::default().fg(Color::Green).bg(Color::Blue);
    let sentinel = "x".repeat(bounds.width as usize);
    let mut expected = ratatui::buffer::Buffer::empty(bounds);
    for y in 0..bounds.height {
        expected.set_stringn(0, y, &sentinel, bounds.width as usize, backdrop);
    }

    for area in [
        Rect::new(17, 6, 76, 18),
        Rect::new(20, 8, 42, 10),
        Rect::new(25, 10, 22, 6),
        Rect::new(30, 12, 10, 4),
    ] {
        for step in 0..4 {
            app.handle_tools_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
            term.draw(|frame| {
                for y in 0..bounds.height {
                    frame.buffer_mut().set_stringn(
                        0,
                        y,
                        &sentinel,
                        bounds.width as usize,
                        backdrop,
                    );
                }
                draw_tools(frame, area, &mut app, workspace_palette());
            })
            .unwrap();
            let actual = term.backend().buffer();
            for y in 0..bounds.height {
                for x in 0..bounds.width {
                    if !area.contains(ratatui::layout::Position::new(x, y)) {
                        assert_eq!(
                            actual[(x, y)],
                            expected[(x, y)],
                            "modal {area:?} changed cell {x},{y}, step {step}"
                        );
                    }
                }
            }
        }
    }
}

#[tokio::test]
async fn agent_group_menu_has_complete_safe_actions() {
    use desktop::AgentAction;
    let dir = tempfile::tempdir().unwrap();
    let root = terminal_sessions::TerminalSessions::root_key(dir.path());
    let mut app = fixture(&root);
    app.workspace_storage = None;
    for _ in 0..4 {
        app.open_terminal_tab();
    }
    let ids = app.agent_session_ids();
    let (a, b, c, d) = (ids[0], ids[1], ids[2], ids[3]);
    assert!(app.set_session_group(a, "Review"));
    assert!(app.set_session_group(b, "Review"));
    assert!(app.set_session_group(d, "Build"));
    let review = app.terminals.group_id(&root, "Review").unwrap();
    let build = app.terminals.group_id(&root, "Build").unwrap();
    // Choose an existing group without typing its name.
    app.open_agent_context(AgentAction::Select(c), 3, 5);
    app.apply_context_action(ContextAction::SessionGroup);
    let menu = app.session.context_menu.as_ref().unwrap();
    assert!(
        matches!(&menu.target, forge_ui::ContextTarget::AgentGroupPicker {id,groups}
        if *id==c && groups==&[review,build])
    );
    app.apply_context_action(ContextAction::GroupDestination(1));
    assert_eq!(
        app.terminals.get(c).unwrap().sidebar_group.as_deref(),
        Some("Build")
    );
    // Group reorder moves the entire block, not only its first session.
    app.open_agent_context(AgentAction::Group(review), 3, 5);
    let menu = app.session.context_menu.as_ref().unwrap();
    assert!(
        !menu
            .items
            .iter()
            .find(|i| i.action == ContextAction::MoveGroupUp)
            .unwrap()
            .enabled
    );
    assert!(
        menu.items
            .iter()
            .find(|i| i.action == ContextAction::MoveGroupDown)
            .unwrap()
            .enabled
    );
    app.apply_context_action(ContextAction::MoveGroupDown);
    assert_eq!(app.agent_session_ids(), [c, d, a, b]);
    assert_eq!(app.terminals.active.as_ref().unwrap().id, d);
    app.open_agent_context(AgentAction::Group(review), 3, 5);
    app.apply_context_action(ContextAction::ToggleSessionGroup);
    assert!(app.terminals.collapsed(&root, "Review"));
    app.open_agent_context(AgentAction::Group(review), 3, 5);
    app.apply_context_action(ContextAction::NewShellInGroup);
    let new = app.terminals.active.as_ref().unwrap().id;
    assert!(!ids.contains(&new));
    assert_eq!(
        app.terminals.get(new).unwrap().sidebar_group.as_deref(),
        Some("Review")
    );
    assert!(!app.terminals.collapsed(&root, "Review"));
    assert!(app.rename_session_group("Review", "Review"));
    assert!(!app.rename_session_group("Review", "Build"));
    // Dissolve the group without terminating or reassigning sessions.
    app.open_agent_context(AgentAction::Group(review), 3, 5);
    app.apply_context_action(ContextAction::DissolveSessionGroup);
    for id in [a, b, new] {
        assert!(app.terminals.get(id).unwrap().sidebar_group.is_none());
        assert!(!app
            .terminals
            .get(id)
            .unwrap()
            .ended
            .load(std::sync::atomic::Ordering::Acquire));
    }
    assert_eq!(app.agent_session_ids(), [c, d, a, b, new]);
    assert_eq!(app.terminals.active.as_ref().unwrap().id, new);
    let snap = app.terminals.snapshot_groups(false).remove(&root).unwrap();
    assert_eq!(snap.tabs.len(), 5);
    assert!(!snap.collapsed_groups.contains("Review"));
    assert_eq!(
        snap.tabs
            .iter()
            .map(|t| t.sidebar_group.as_deref())
            .collect::<Vec<_>>(),
        [Some("Build"), Some("Build"), None, None, None]
    );
}

#[tokio::test]
async fn agent_compact_shell_and_visible_menu_are_clickable() {
    use desktop::AgentAction;
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.open_terminal_tab();
    app.open_terminal_tab();
    let ids = app.agent_session_ids();
    let active = ids[1];
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(32, 18)).unwrap();
    app.agent_hits.clear();
    term.draw(|f| draw_agent_sidebar(f, Rect::new(0, 0, 25, 18), &mut app, workspace_palette()))
        .unwrap();
    for id in ids {
        assert_eq!(
            app.agent_hits
                .iter()
                .filter(|(_, action)| *action == AgentAction::Select(id))
                .count(),
            1
        );
    }
    let menu = app
        .agent_hits
        .iter()
        .find(|(_, action)| *action == AgentAction::Menu(active, false))
        .unwrap()
        .0;
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: menu.x + 1,
        row: menu.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(
        matches!(app.session.context_menu.as_ref().map(|m|&m.target),Some(forge_ui::ContextTarget::AgentSession{id,group:false}) if *id==active)
    );
    let menu = app.session.context_menu.as_ref().unwrap();
    assert!(menu
        .items
        .iter()
        .any(|i| i.action == ContextAction::CloseSession && i.enabled));
    assert!(!menu
        .items
        .iter()
        .any(|i| i.action.label().contains("Detach")));
    assert_eq!(app.terminals.active.as_ref().unwrap().id, active);
}

#[tokio::test]
async fn selected_agent_session_has_a_separate_quick_close_button() {
    use desktop::AgentAction;
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.open_terminal_tab();
    app.open_terminal_tab();
    app.config.confirm_session_close = true;
    let active = app.terminals.active.as_ref().unwrap().id;
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 18)).unwrap();
    app.agent_hits.clear();
    term.draw(|f| draw_agent_sidebar(f, Rect::new(0, 0, 40, 18), &mut app, workspace_palette()))
        .unwrap();

    let menu = app
        .agent_hits
        .iter()
        .find(|(_, action)| *action == AgentAction::Menu(active, false))
        .unwrap()
        .0;
    let close = app
        .agent_hits
        .iter()
        .find(|(_, action)| *action == AgentAction::Close(active))
        .unwrap()
        .0;
    assert_eq!(menu.y, close.y);
    assert_eq!(
        menu.right(),
        close.x,
        "close must sit immediately after the menu"
    );
    assert_eq!(close.width, 3);
    assert_eq!(
        app.agent_hits.action_at(close.x + 1, close.y),
        Some(AgentAction::Close(active))
    );
    assert_eq!(
        term.backend().buffer()[(close.x + 1, close.y)].symbol(),
        "×"
    );
    let p = workspace_palette();
    for x in close.x..close.right() {
        assert_eq!(term.backend().buffer()[(x, close.y)].bg, p.selection);
    }
    assert_eq!(term.backend().buffer()[(close.x + 1, close.y)].fg, p.fg);

    app.agent_hits.hover_at(close.x + 1, close.y);
    app.agent_hits.clear();
    term.draw(|f| draw_agent_sidebar(f, Rect::new(0, 0, 40, 18), &mut app, p))
        .unwrap();
    let hovered = &term.backend().buffer()[(close.x + 1, close.y)];
    assert_eq!(hovered.fg, p.error);
    assert_eq!(hovered.bg, mix_surface(p.selection, p.error, 18));
    app.agent_hits.clear_hover();
    app.agent_hits.clear();
    term.draw(|f| draw_agent_sidebar(f, Rect::new(0, 0, 40, 18), &mut app, p))
        .unwrap();
    let restored = &term.backend().buffer()[(close.x + 1, close.y)];
    assert_eq!(restored.fg, p.fg);
    assert_eq!(restored.bg, p.selection);

    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: close.x + 1,
        row: close.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(matches!(
        app.tools.panel.as_ref().map(|panel| &panel.kind),
        Some(tools::PanelKind::Confirm(tools::Operation::CloseSession(id))) if *id == active
    ));
    assert!(app.terminals.get(active).is_some());
}

#[tokio::test]
async fn agent_launch_toolbar_has_separate_stable_hit_targets() {
    use desktop::AgentAction;
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.switch_desktop(desktop::Desktop::Agent);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(50, 20)).unwrap();
    for width in [21, 24, 25, 26, 39, 40] {
        app.agent_hits.clear();
        term.draw(|f| {
            draw_agent_sidebar(f, Rect::new(0, 0, width, 20), &mut app, workspace_palette())
        })
        .unwrap();
        let at = |action| app.agent_hits.iter().find(|(_, a)| *a == action).unwrap().0;
        let agent = at(AgentAction::NewAgent);
        let shell = at(AgentAction::NewShell);
        let orchestrator = at(AgentAction::NewOrchestrator);
        let group = at(AgentAction::NewGroup);
        let find = at(AgentAction::Goto);
        assert_eq!(orchestrator.y, group.y);
        assert!(orchestrator.right() < group.x);
        assert_eq!(
            app.agent_hits.action_at(group.x + group.width / 2, group.y),
            Some(AgentAction::NewGroup)
        );
        assert_eq!(agent.y, shell.y);
        assert!(agent.right() < shell.x);
        assert_eq!(agent.width, shell.width);
        assert_eq!(agent.width, orchestrator.width);
        assert_eq!(agent.width, group.width);
        assert_eq!(agent.x, orchestrator.x);
        assert_eq!(shell.x, group.x);
        assert_eq!(shell.x - agent.right(), 1);
        for button in [agent, shell, orchestrator, group] {
            let buffer = term.backend().buffer();
            assert_eq!(buffer[(button.x, button.y)].symbol(), " ");
            assert_eq!(
                buffer[(button.x + 1, button.y)].symbol(),
                "+",
                "all button labels start at the same one-cell inset"
            );
        }
        assert_eq!(app.agent_hits.action_at(agent.right(), agent.y), None);
        assert_eq!(
            app.agent_hits
                .action_at(orchestrator.right(), orchestrator.y),
            None
        );
        let label: String = (orchestrator.x..orchestrator.right())
            .map(|x| term.backend().buffer()[(x, orchestrator.y)].symbol())
            .collect();
        assert!(label.trim().starts_with("+ Orch"), "{label:?}");
        assert!(find.y < agent.y);
        assert!(orchestrator.y > agent.y);
        assert_eq!(
            app.agent_hits.action_at(orchestrator.x + 2, orchestrator.y),
            Some(AgentAction::NewOrchestrator)
        );
        assert_eq!(
            app.agent_hits.action_at(agent.x + agent.width / 2, agent.y),
            Some(AgentAction::NewAgent)
        );
        assert_eq!(
            app.agent_hits.action_at(shell.x + shell.width / 2, shell.y),
            Some(AgentAction::NewShell)
        );
    }
}

#[tokio::test]
async fn agent_launch_buttons_have_visible_surfaces_in_every_theme() {
    use desktop::AgentAction;
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.switch_desktop(desktop::Desktop::Agent);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 25)).unwrap();
    for name in [
        "current",
        "vscode-dark",
        "vscode-black",
        "github-dark",
        "nord",
    ] {
        let p = pane_palette(theme_palette(Some(name)), PaneKind::AgentSidebar);
        app.agent_hits.clear_hover();
        app.agent_hits.clear();
        let paint = |term: &mut ratatui::Terminal<ratatui::backend::TestBackend>, app: &mut App| {
            term.draw(|f| draw_agent_sidebar(f, Rect::new(0, 0, 40, 25), app, p))
                .unwrap();
        };
        paint(&mut term, &mut app);
        let at = |action| app.agent_hits.iter().find(|(_, a)| *a == action).unwrap().0;
        let agent = at(AgentAction::NewAgent);
        let shell = at(AgentAction::NewShell);
        let orch = at(AgentAction::NewOrchestrator);
        let group = at(AgentAction::NewGroup);
        let find = at(AgentAction::Goto);
        let buf = term.backend().buffer();
        for r in [agent, shell, orch, group, find] {
            let bg = buf[(r.x, r.y)].bg;
            assert_ne!(bg, p.bg, "{name}: button must be filled");
            assert!((r.x..r.right()).all(|x| buf[(x, r.y)].bg == bg));
            if let (Color::Rgb(r, g, b), Color::Rgb(br, bg, bb)) = (p.bg, bg) {
                assert!(
                    r.abs_diff(br).max(g.abs_diff(bg)).max(b.abs_diff(bb)) >= 25,
                    "{name}: button background must not blend into sidebar"
                );
            }
        }
        assert_eq!(orch.y, agent.y + 2);
        assert_eq!(buf[(agent.x, agent.y + 1)].bg, p.bg);
        assert_eq!(app.agent_hits.action_at(agent.x, agent.y + 1), None);
        let idle = buf[(shell.x, shell.y)].bg;
        app.agent_hits.hover_at(shell.x + 1, shell.y);
        app.agent_hits.clear();
        paint(&mut term, &mut app);
        assert_ne!(
            term.backend().buffer()[(shell.x, shell.y)].bg,
            idle,
            "{name}: hover"
        );
    }
}

#[tokio::test]
async fn prune_exited_sessions_preserves_group_lead_live_and_unrelated_tabs() {
    use desktop::AgentAction;
    use forge_ui::ContextAction;
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.config.terminal_persistence = forge_config::TerminalPersistence::Off;
    app.workspace_storage = None;
    app.switch_desktop(desktop::Desktop::Agent);
    let root = terminal_sessions::TerminalSessions::root_key(app.files.root());
    let mut ids = Vec::new();
    for name in ["Team", "Team", "Team", "Other", "Team"] {
        app.open_terminal_tab();
        let id = app.terminals.active.as_ref().unwrap().id;
        assert!(app.set_session_group(id, name));
        ids.push(id);
    }
    let group = app.terminals.group_id(&root, "Team").unwrap();
    app.terminals.get_mut(ids[0]).unwrap().is_controller = true;
    for id in &ids[..4] {
        let term = app.terminals.get(*id).unwrap();
        term.ended.store(true, std::sync::atomic::Ordering::Release);
    }
    assert_eq!(app.terminals.prunable_members(&root, group).len(), 2);
    app.open_agent_context(AgentAction::Group(group), 2, 4);
    app.apply_context_action(ContextAction::PruneExitedSessions);
    assert!(app.terminals.get(ids[1]).is_none());
    assert!(app.terminals.get(ids[2]).is_none());
    assert!(app.terminals.get(ids[0]).is_some());
    assert!(app.terminals.get(ids[3]).is_some());
    assert_eq!(app.terminals.active.as_ref().unwrap().id, ids[4]);
    assert!(app.terminals.group(&root, group).is_some());
    app.open_agent_context(AgentAction::Group(group), 2, 4);
    let menu = &app.session.context_menu.as_ref().unwrap().items;
    assert!(menu
        .iter()
        .any(|i| i.action == ContextAction::PruneExitedSessions && !i.enabled));
}

#[tokio::test]
async fn close_agent_group_confirms_once_and_refuses_a_changed_scope() {
    use desktop::AgentAction;
    use forge_ui::ContextAction;
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.config.terminal_persistence = forge_config::TerminalPersistence::Off;
    app.config.confirm_session_close = false;
    app.workspace_storage = None;
    app.switch_desktop(desktop::Desktop::Agent);
    let root = terminal_sessions::TerminalSessions::root_key(app.files.root());
    let mut ids = Vec::new();
    for _ in 0..3 {
        app.open_terminal_tab();
        ids.push(app.terminals.active.as_ref().unwrap().id);
    }
    let (a, b, outside) = (ids[0], ids[1], ids[2]);
    assert!(app.set_session_group(a, "Shutdown fixture"));
    assert!(app.set_session_group(b, "Shutdown fixture"));
    assert!(app.set_session_group(outside, "Other"));
    let group = app.terminals.group_id(&root, "Shutdown fixture").unwrap();
    let request = |app: &mut App| {
        app.open_agent_context(AgentAction::Group(group), 2, 4);
        let menu = &app.session.context_menu.as_ref().unwrap().items;
        assert!(menu
            .iter()
            .any(|i| i.action == ContextAction::DissolveSessionGroup));
        assert!(menu
            .iter()
            .any(|i| i.action == ContextAction::CloseSessionGroup && i.enabled));
        app.apply_context_action(ContextAction::CloseSessionGroup);
        assert!(matches!(
            app.tools.panel.as_ref().map(|p| &p.kind),
            Some(tools::PanelKind::Confirm(
                tools::Operation::CloseSessionGroup(_)
            ))
        ));
    };
    request(&mut app);
    app.handle_tools_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(ids.iter().all(|id| app.terminals.get(*id).is_some()));
    request(&mut app);
    assert!(app.set_session_group(b, "Other"));
    app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.session.status.contains("membership changed"));
    assert!(ids.iter().all(|id| app.terminals.get(*id).is_some()));
    assert!(app.set_session_group(b, "Shutdown fixture"));
    request(&mut app);
    app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.terminals.group(&root, group).is_none());
    assert!(app.terminals.get(a).is_none() && app.terminals.get(b).is_none());
    assert!(app.terminals.get(outside).is_some());
    assert!(app.terminals.group_id(&root, "Other").is_some());
}

#[tokio::test]
async fn agent_sidebar_group_spacing_has_no_pointer_hit_and_status_aligns_right() {
    use desktop::AgentAction;
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.config.terminal_persistence = forge_config::TerminalPersistence::Off;
    app.switch_desktop(desktop::Desktop::Agent);
    let root = terminal_sessions::TerminalSessions::root_key(app.files.root());
    assert!(app.create_agent_group("First"));
    assert!(app.create_agent_group("Second"));
    app.open_terminal_tab();
    let lead = app.terminals.active.as_ref().unwrap().id;
    assert!(app.set_session_group(lead, "Second"));
    let active = app.terminals.active.as_mut().unwrap();
    active.name = "Codex".into();
    active.is_controller = true;
    assert!(active.set_session_alias("Second"));
    let group = app.terminals.group_id(&root, "Second").unwrap();
    let status = app
        .terminals
        .active
        .as_ref()
        .unwrap()
        .agent_status()
        .label();
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(32, 25)).unwrap();
    app.agent_hits.clear();
    term.draw(|f| draw_agent_sidebar(f, Rect::new(0, 0, 32, 25), &mut app, workspace_palette()))
        .unwrap();
    let group_row = app
        .agent_hits
        .iter()
        .find(|(_, a)| *a == AgentAction::Group(group))
        .unwrap()
        .0;
    assert!(group_row.y > 0);
    assert_eq!(app.agent_hits.action_at(3, group_row.y - 1), None);
    let regions: Vec<_> = app
        .agent_hits
        .iter()
        .filter(|(_, a)| *a == AgentAction::Select(lead))
        .map(|(r, _)| *r)
        .collect();
    assert_eq!(
        regions.len(),
        1,
        "status-only detail row must be eliminated"
    );
    let row = regions[0];
    let line: String = (row.x..row.right())
        .map(|x| term.backend().buffer()[(x, row.y)].symbol())
        .collect();
    assert!(line.contains("Lead · Codex"), "{line:?}");
    assert!(line.ends_with(&format!("{status} ")), "{line:?}");
    let count_line: String = (0..28)
        .map(|x| term.backend().buffer()[(x, group_row.y)].symbol())
        .collect();
    assert!(count_line.trim_end().ends_with("1"), "{count_line:?}");
    assert_eq!(
        app.agent_hits.action_at(row.right() - 2, row.y),
        Some(AgentAction::Select(lead))
    );
    assert_eq!(row.x, 1, "list content should have a left inset");
    assert_eq!(term.backend().buffer()[(row.x + 1, row.y)].symbol(), "│");
    assert_eq!(app.agent_hits.action_at(0, row.y), None);
    assert_eq!(
        term.backend().buffer()[(0, row.y)].bg,
        workspace_palette().bg
    );
}

#[tokio::test]
async fn controller_sidebar_distinguishes_the_lead_and_quiet_empty_groups() {
    use desktop::AgentAction;
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.config.terminal_persistence = forge_config::TerminalPersistence::Off;
    app.switch_desktop(desktop::Desktop::Agent);
    let root = terminal_sessions::TerminalSessions::root_key(app.files.root());
    assert!(app.create_agent_group("Empty"));
    app.open_terminal_tab();
    let lead = app.terminals.active.as_ref().unwrap().id;
    assert!(app.set_session_group(lead, "Orchestrator 3"));
    let active = app.terminals.active.as_mut().unwrap();
    active.name = "Codex".into();
    active.is_controller = true;
    assert!(active.set_session_alias("Orchestrator 3"));

    let empty = app.terminals.group_id(&root, "Empty").unwrap();
    let mut output = ratatui::Terminal::new(ratatui::backend::TestBackend::new(25, 16)).unwrap();
    let paint = |terminal: &mut ratatui::Terminal<ratatui::backend::TestBackend>, app: &mut App| {
        app.agent_hits.clear();
        terminal
            .draw(|f| draw_agent_sidebar(f, Rect::new(0, 0, 25, 16), app, workspace_palette()))
            .unwrap();
    };
    paint(&mut output, &mut app);
    let frame = output.backend().buffer();
    let screen = (0..16)
        .map(|y| (0..25).map(|x| frame[(x, y)].symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(screen.contains("Lead · Codex"), "{screen}");
    assert_eq!(screen.matches("Orchestrator 3").count(), 1, "{screen}");
    assert!(!screen.contains("Empty (0)"), "{screen}");
    assert!(!app
        .agent_hits
        .iter()
        .any(|(_, a)| *a == AgentAction::Menu(empty, true)));

    let empty_row = app
        .agent_hits
        .iter()
        .find(|(_, a)| *a == AgentAction::Group(empty))
        .unwrap()
        .0;
    app.agent_hits.hover_at(empty_row.x + 2, empty_row.y);
    paint(&mut output, &mut app);
    assert!(app
        .agent_hits
        .iter()
        .any(|(_, a)| *a == AgentAction::Menu(empty, true)));
}

#[tokio::test]
async fn agent_profile_menu_stays_under_sidebar_button_after_discovery() {
    use desktop::AgentAction;
    use forge_ui::{ContextAction, ContextTarget};
    use std::sync::{Arc, Mutex};
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.switch_desktop(desktop::Desktop::Agent);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 25)).unwrap();
    app.agent_hits.clear();
    term.draw(|f| draw_agent_sidebar(f, Rect::new(5, 3, 25, 20), &mut app, workspace_palette()))
        .unwrap();
    let anchor = app
        .agent_hits
        .iter()
        .find(|(_, a)| *a == AgentAction::NewAgent)
        .unwrap()
        .0;
    // Simulate discovery without starting an external worker.
    app.shell_profiles = None;
    let pending = Arc::new(Mutex::new(None));
    app.shell_discovery = Some(pending.clone());
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: anchor.x + 1,
        row: anchor.y,
        modifiers: KeyModifiers::NONE,
    });
    let menu = app.session.context_menu.as_ref().unwrap();
    assert!(matches!(menu.target, ContextTarget::AgentProfiles));
    assert_eq!((menu.anchor_x, menu.anchor_y), (anchor.x, anchor.bottom()));
    let profile = |id: &str, is_agent| embedded_terminal::shell::ShellProfile {
        id: id.into(),
        name: id.into(),
        is_agent,
        command: PathBuf::from("bash"),
        args: Vec::new(),
        env: Default::default(),
        cwd: None,
        #[cfg(windows)]
        wsl: false,
    };
    *pending.lock().unwrap() = Some(vec![
        profile("shell", false),
        profile("Codex", true),
        profile("another-shell", false),
        profile("Grok", true),
    ]);
    app.poll_shell_discovery();
    let menu = app.session.context_menu.as_ref().unwrap();
    assert_eq!((menu.anchor_x, menu.anchor_y), (anchor.x, anchor.bottom()));
    assert_eq!(
        menu.items
            .iter()
            .map(|item| item.action)
            .collect::<Vec<_>>(),
        [
            ContextAction::ShellProfile(1),
            ContextAction::ShellProfile(3),
            ContextAction::AddAgent,
            ContextAction::ShellConfigure
        ]
    );
    assert!(matches!(menu.target, ContextTarget::AgentProfiles));
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.session.context_menu.is_none());
}

#[tokio::test]
async fn agent_launch_ignores_saved_descriptor_count_and_preserves_history() {
    let dir = tempfile::tempdir().unwrap();
    let root = terminal_sessions::TerminalSessions::root_key(dir.path());
    let mut app = fixture(&root);
    app.workspace_storage = None;
    app.config.terminal = forge_config::TerminalConfig::default();
    app.config.max_live_sessions = 16;
    app.switch_desktop(desktop::Desktop::Agent);
    app.open_terminal_tab();
    let original = app.terminals.active.as_ref().unwrap().id;
    let mut group = terminal_sessions::RestorableGroup::default();
    let descriptor = app
        .terminals
        .active
        .as_ref()
        .unwrap()
        .recovery_descriptor(false);
    for _ in 0..10 {
        group.tabs.push(descriptor.clone());
    }
    // A separate store round-trips descriptors independently of live capacity.
    let mut store = terminal_sessions::TerminalSessions::default();
    store.restore_descriptors(&root, group.clone());
    assert_eq!(store.saved_tabs(&root).len(), 10);
    // Populate the actual project with saved entries, without restarting them.
    for tab in group.tabs {
        app.terminals.put_saved_back(&root, 0, tab);
    }
    let profile = embedded_terminal::shell::ShellProfile {
        id: "test-agent".into(),
        name: "Test Agent".into(),
        is_agent: true,
        #[cfg(not(windows))]
        command: PathBuf::from("/bin/bash"),
        #[cfg(windows)]
        command: std::env::var_os("COMSPEC")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("cmd.exe")),
        #[cfg(not(windows))]
        args: Vec::new(),
        #[cfg(windows)]
        args: vec!["/D".into(), "/Q".into()],
        env: Default::default(),
        cwd: None,
        #[cfg(windows)]
        wsl: false,
    };
    app.shell_profiles = Some(vec![profile]);
    app.choose_shell_profile(0, false);
    assert_ne!(
        app.terminals.active.as_ref().unwrap().id,
        original,
        "{}",
        app.session.status
    );
    assert!(app.terminals.active.as_ref().unwrap().is_agent());
    assert_eq!(app.terminals.saved_tabs(&root).len(), 10);
    assert_eq!(
        app.terminals
            .snapshot_groups(false)
            .get(&root)
            .unwrap()
            .tabs
            .len(),
        12
    );
    app.config.max_live_sessions = 2;
    app.choose_shell_profile(0, false);
    assert!(app
        .session
        .status
        .starts_with("Cannot launch Test Agent: Global live session limit"));
    assert_eq!(app.terminals.live_count(), 2);
}

#[cfg(unix)]
#[tokio::test]
async fn agent_sidebar_separates_history_unknown_and_confirmed_stale_records() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.workspace_storage = None;
    app.config.terminal = forge_config::TerminalConfig::default();
    app.config.terminal_persistence = forge_config::TerminalPersistence::Off;
    app.switch_desktop(desktop::Desktop::Agent);
    let tab = |label: &str, runtime_id: Option<String>| embedded_terminal::RestorableTab {
        context_binding: crate::group_context::Binding::Unbound,
        runtime_id,
        profile_id: None,
        sidebar_rank: None,
        sidebar_group: None,
        session_alias: None,
        agent_name: None,
        label: label.into(),
        initial_cwd: dir.path().to_path_buf(),
        reported_cwd: None,
        process_cwd: None,
        history: None,
    };
    app.terminals
        .put_saved_back(dir.path(), 0, tab("old shell", None));
    app.terminals.put_saved_back(
        dir.path(),
        1,
        tab("retained task", Some("missing-fixture-id".into())),
    );
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 25)).unwrap();
    let paint = |t: &mut ratatui::Terminal<ratatui::backend::TestBackend>, app: &mut App| {
        app.agent_hits.clear();
        t.draw(|f| draw_agent_sidebar(f, Rect::new(0, 0, 30, 25), app, workspace_palette()))
            .unwrap();
    };
    paint(&mut term, &mut app);
    app.terminals.set_runtime_listing(None);
    paint(&mut term, &mut app);
    let unknown: String = term
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(unknown.contains("Status unknown") && unknown.contains("retained task"));
    assert!(!unknown.contains("Recent") && !unknown.contains("old shell"));
    let root = terminal_sessions::TerminalSessions::root_key(dir.path());
    let info = forge_runtime::SessionInfo {
        id: "missing-fixture-id".into(),
        workspace: Some(root.clone()),
        profile_id: None,
        name: None,
        agent_name: None,
        agent_name_custom: false,
        is_agent: true,
        coordination: None,
        pid: None,
        cwd: root.clone(),
        rows: 24,
        cols: 80,
        exit_code: Some(0),
        eof: Some(true),
        archive_bytes: Some(1),
        checkpoint_bytes: None,
    };
    for (exit_code, eof) in [(Some(0), false), (None, true)] {
        let draining = forge_runtime::SessionInfo {
            exit_code,
            eof: Some(eof),
            archive_bytes: None,
            ..info.clone()
        };
        let listing = std::slice::from_ref(&draining);
        assert_eq!(app.terminals.live_process_count(listing), 1);
        app.terminals.set_runtime_listing(Some(listing));
        paint(&mut term, &mut app);
        let text: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("Finishing") && !text.contains("Recent"));
    }
    assert_eq!(
        app.terminals
            .live_process_count(std::slice::from_ref(&info)),
        0
    );
    app.terminals.set_runtime_listing(Some(&[info]));
    paint(&mut term, &mut app);
    let archived: String = term
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(archived.contains("Recent (1)") && archived.contains("Read-only output"));
    app.terminals.set_runtime_listing(Some(&[]));
    paint(&mut term, &mut app);
    let confirmed: String = term
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(!confirmed.contains("Recent") && !confirmed.contains("retained task"));
    assert_eq!(app.terminals.live_count(), 0);
    // Launch records still work through the explicit terminal restore menu.
    let menu_root = app.files.root().to_path_buf();
    app.apply_saved_terminal_action(menu_root, ContextAction::RestoreTerminal(0));
    assert_eq!(app.terminals.live_count(), 1);
    assert_eq!(app.terminals.saved_tabs(dir.path()).len(), 1);
}

#[tokio::test]
async fn agent_duplicate_and_confirmed_restart_preserve_placement_and_original_on_failure() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = fixture(dir.path());
    app.workspace_storage = None;
    app.config.terminal = forge_config::TerminalConfig::default();
    app.config.terminal_persistence = forge_config::TerminalPersistence::Off;
    app.config.max_live_sessions = 16;
    app.open_terminal_tab();
    let first = app.terminals.active.as_ref().unwrap().id;
    assert!(app.set_session_group(first, "Build"));
    assert!(app.rename_agent_session(first, "Original"));
    app.apply_agent_context(first, false, ContextAction::DuplicateSession);
    let duplicate = app.terminals.active.as_ref().unwrap().id;
    assert_ne!(first, duplicate);
    assert_eq!(
        app.terminals
            .get(duplicate)
            .unwrap()
            .sidebar_group
            .as_deref(),
        Some("Build")
    );
    assert!(app
        .terminals
        .get(duplicate)
        .unwrap()
        .session_alias
        .is_none());
    let rank = app.terminals.get(first).unwrap().sidebar_rank;
    app.config.max_live_sessions = 2;
    app.apply_agent_context(first, false, ContextAction::RestartSession);
    assert!(
        matches!(app.tools.panel.as_ref().unwrap().kind,tools::PanelKind::Confirm(tools::Operation::RestartSession(id)) if id==first)
    );
    app.start_tool_operation(tools::Operation::RestartSession(first), None);
    assert!(app.terminals.get(first).is_some());
    assert_eq!(app.terminals.live_count(), 2);
    assert!(app.session.status.starts_with("Cannot launch replacement"));
    app.config.max_live_sessions = 16;
    app.apply_agent_context(first, false, ContextAction::RestartSession);
    app.start_tool_operation(tools::Operation::RestartSession(first), None);
    let replacement = app.terminals.active.as_ref().unwrap().id;
    assert!(app.terminals.get(first).is_some());
    assert_eq!(app.terminals.live_count(), 3);
    assert!(
        matches!(app.tools.panel.as_ref().unwrap().kind,tools::PanelKind::Confirm(tools::Operation::FinishRestart{original,replacement:r}) if original==first && r==replacement)
    );
    // Simulate exit notification before final confirmation; no old PTY is closed.
    app.terminals
        .get(replacement)
        .unwrap()
        .ended
        .store(true, std::sync::atomic::Ordering::Release);
    app.start_tool_operation(
        tools::Operation::FinishRestart {
            original: first,
            replacement,
        },
        None,
    );
    assert!(app.terminals.get(first).is_some());
    assert!(app.session.status.contains("original retained"));
    app.close_terminal_tab_now(replacement);
    app.apply_agent_context(first, false, ContextAction::RestartSession);
    app.start_tool_operation(tools::Operation::RestartSession(first), None);
    let replacement = app.terminals.active.as_ref().unwrap().id;
    app.start_tool_operation(
        tools::Operation::FinishRestart {
            original: first,
            replacement,
        },
        None,
    );
    assert!(app.terminals.get(first).is_none());
    let restarted = app.terminals.active.as_ref().unwrap();
    assert_eq!(restarted.sidebar_rank, rank);
    assert_eq!(restarted.sidebar_group.as_deref(), Some("Build"));
    assert_eq!(restarted.session_alias.as_deref(), Some("Original"));
    assert_eq!(app.terminals.live_count(), 2);
}

#[tokio::test]
async fn agent_empty_group_profile_launch_drag_and_persistence() {
    use desktop::AgentAction;
    let dir = tempfile::tempdir().unwrap();
    // Group IDs are stored under the canonical runtime workspace key.
    let root = terminal_sessions::TerminalSessions::root_key(dir.path());
    let mut app = fixture(&root);
    app.workspace_storage = None;
    app.config.terminal = forge_config::TerminalConfig::default();
    app.config.terminal_persistence = forge_config::TerminalPersistence::Off;
    app.config.max_live_sessions = 16;
    app.switch_desktop(desktop::Desktop::Agent);
    assert!(app.create_agent_group("Empty"));
    let empty = app.terminals.group_id(&root, "Empty").unwrap();
    assert!(!app.create_agent_group("Empty"));
    assert_eq!(app.terminals.live_count(), 0);
    let snapshot = app.terminals.snapshot_groups(false).remove(&root).unwrap();
    let mut restored = terminal_sessions::TerminalSessions::default();
    restored.restore_descriptors(
        &root,
        serde_json::from_str(&serde_json::to_string(&snapshot).unwrap()).unwrap(),
    );
    assert_eq!(restored.empty_group_names(&root), ["Empty"]);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    let paint = |t: &mut ratatui::Terminal<ratatui::backend::TestBackend>, app: &mut App| {
        app.agent_hits.clear();
        t.draw(|f| draw_agent_sidebar(f, Rect::new(0, 0, 30, 30), app, workspace_palette()))
            .unwrap();
    };
    paint(&mut term, &mut app);
    let anchor = app
        .agent_hits
        .iter()
        .find(|(_, a)| *a == AgentAction::Group(empty))
        .unwrap()
        .0;
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: anchor.x + 3,
        row: anchor.y,
        modifiers: KeyModifiers::NONE,
    });
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: anchor.x + 3,
        row: anchor.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.active_group_chat(), Some(empty));
    app.open_agent_context(AgentAction::Group(empty), anchor.x + 3, anchor.y);
    assert!(
        matches!(app.session.context_menu.as_ref().unwrap().target,forge_ui::ContextTarget::NamedAgentGroup{id,..} if id==empty)
    );
    let profile = embedded_terminal::shell::ShellProfile {
        id: "fixture-agent".into(),
        name: "Fixture".into(),
        is_agent: true,
        #[cfg(not(windows))]
        command: PathBuf::from("/bin/bash"),
        #[cfg(windows)]
        command: std::env::var_os("COMSPEC")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("cmd.exe")),
        #[cfg(not(windows))]
        args: Vec::new(),
        #[cfg(windows)]
        args: vec!["/D".into(), "/Q".into()],
        env: Default::default(),
        cwd: None,
        #[cfg(windows)]
        wsl: false,
    };
    app.shell_profiles = Some(vec![profile]);
    app.apply_context_action(ContextAction::NewAgentInGroup);
    assert!(
        matches!(&app.session.context_menu.as_ref().unwrap().target,forge_ui::ContextTarget::GroupAgentProfiles{root:r,id} if r==&root&&*id==empty)
    );
    app.apply_context_action(ContextAction::ShellProfile(0));
    let first = app.terminals.active.as_ref().unwrap().id;
    assert!(app.terminals.get(first).unwrap().is_agent());
    assert_eq!(
        app.terminals.get(first).unwrap().sidebar_group.as_deref(),
        Some("Empty")
    );
    app.open_terminal_tab();
    let second = app.terminals.active.as_ref().unwrap().id;
    app.set_session_group(second, "Empty");
    app.open_terminal_tab();
    let third = app.terminals.active.as_ref().unwrap().id;
    app.set_session_group(third, "Other");
    let other = app.terminals.group_id(&root, "Other").unwrap();
    paint(&mut term, &mut app);
    let at = |app: &App, action| app.agent_hits.iter().find(|(_, a)| *a == action).unwrap().0;
    let from = at(&app, AgentAction::Group(empty));
    let to = at(&app, AgentAction::Group(other));
    for (kind, r) in [
        (MouseEventKind::Down(MouseButton::Left), from),
        (MouseEventKind::Drag(MouseButton::Left), to),
        (MouseEventKind::Up(MouseButton::Left), to),
    ] {
        app.handle_mouse(MouseEvent {
            kind,
            column: r.x + 3,
            row: r.y,
            modifiers: KeyModifiers::NONE,
        });
    }
    assert_eq!(app.agent_session_ids(), [third, first, second]);
    assert!(!app.terminals.collapsed(&root, "Empty"));
    paint(&mut term, &mut app);
    let r = at(&app, AgentAction::ToggleGroup(empty));
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: r.x + 1,
        row: r.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.terminals.collapsed(&root, "Empty"));
    app.open_agent_context(AgentAction::Select(first), 3, 3);
    app.apply_context_action(ContextAction::SessionDetails);
    let info = app.session.context_menu.as_ref().unwrap();
    assert!(matches!(info.target, forge_ui::ContextTarget::SessionInfo));
    assert!(info.labels.values().any(|s| s == "Group: Empty"));
    assert!(info.labels.values().any(|s| s.starts_with("Source: ")));
}

#[tokio::test]
async fn agent_saved_record_search_and_forget_are_explicit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let mut app = fixture(&root);
    app.workspace_storage = None;
    app.config.terminal_persistence = forge_config::TerminalPersistence::Off;
    let tab = embedded_terminal::RestorableTab {
        context_binding: crate::group_context::Binding::Unbound,
        runtime_id: None,
        profile_id: None,
        sidebar_rank: Some(0),
        sidebar_group: None,
        session_alias: None,
        agent_name: None,
        label: "Unattached fixture".into(),
        initial_cwd: root.clone(),
        reported_cwd: None,
        process_cwd: None,
        history: None,
    };
    app.terminals.put_saved_back(&root, 0, tab.clone());
    app.open_tools(tools::PanelKind::Sessions);
    assert!(app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .any(|row| row.label.contains("Unattached fixture")));
    app.close_tools();
    app.open_agent_context(desktop::AgentAction::Saved(0), 3, 3);
    app.apply_context_action(ContextAction::ForgetSavedTerminal(0));
    assert!(matches!(
        app.tools.panel.as_ref().unwrap().kind,
        tools::PanelKind::Confirm(tools::Operation::ForgetSavedSession { .. })
    ));
    assert_eq!(app.terminals.saved_tabs(&root).len(), 1);
    app.start_tool_operation(
        tools::Operation::ForgetSavedSession {
            root: root.clone(),
            index: 0,
            expected: Box::new(tab),
        },
        None,
    );
    assert!(app.terminals.saved_tabs(&root).is_empty());
    assert_eq!(app.terminals.live_count(), 0);
}

#[tokio::test]
async fn agent_group_identity_and_placement_survive_member_removal_and_legacy_migration() {
    use desktop::AgentAction;
    use terminal_sessions::SidebarBlock;
    let dir = tempfile::tempdir().unwrap();
    let root = terminal_sessions::TerminalSessions::root_key(dir.path());
    let mut app = fixture(&root);
    app.workspace_storage = None;
    app.config.terminal = forge_config::TerminalConfig::default();
    app.config.terminal_persistence = forge_config::TerminalPersistence::Off;
    for _ in 0..3 {
        app.open_terminal_tab();
    }
    let ids = app.agent_session_ids();
    let (a, b, c) = (ids[0], ids[1], ids[2]);
    assert!(app.set_session_group(a, "Build"));
    assert!(app.set_session_group(c, "Build"));
    let gid = app.terminals.group_id(&root, "Build").unwrap();
    assert_eq!(
        app.terminals.sidebar_blocks(&root),
        [SidebarBlock::Group(gid), SidebarBlock::Session(b)]
    );
    // Closing the first member must not shift the group past the standalone session.
    app.close_terminal_tab_now(a);
    assert_eq!(app.agent_session_ids(), [c, b]);
    assert_eq!(
        app.terminals.sidebar_blocks(&root),
        [SidebarBlock::Group(gid), SidebarBlock::Session(b)]
    );
    app.close_terminal_tab_now(c);
    assert!(app.terminals.group_members(&root, gid).is_empty());
    assert_eq!(
        app.terminals.sidebar_blocks(&root),
        [SidebarBlock::Group(gid), SidebarBlock::Session(b)]
    );
    assert!(app.create_agent_group("Review"));
    let other = app.terminals.group_id(&root, "Review").unwrap();
    assert!(app.rename_session_group("Build", "Renamed"));
    assert_eq!(app.terminals.group_id(&root, "Renamed"), Some(gid));
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    app.agent_hits.clear();
    terminal
        .draw(|f| draw_agent_sidebar(f, Rect::new(0, 0, 30, 30), &mut app, workspace_palette()))
        .unwrap();
    let at = |action| app.agent_hits.iter().find(|(_, a)| *a == action).unwrap().0;
    let from = at(AgentAction::Group(gid));
    let to = at(AgentAction::Group(other));
    for (kind, r) in [
        (MouseEventKind::Down(MouseButton::Left), from),
        (MouseEventKind::Drag(MouseButton::Left), to),
        (MouseEventKind::Up(MouseButton::Left), to),
    ] {
        app.handle_mouse(MouseEvent {
            kind,
            column: r.x + 3,
            row: r.y,
            modifiers: KeyModifiers::NONE,
        });
    }
    assert_eq!(
        app.terminals.sidebar_blocks(&root),
        [
            SidebarBlock::Session(b),
            SidebarBlock::Group(other),
            SidebarBlock::Group(gid)
        ]
    );
    let snap = app.terminals.snapshot_groups(false).remove(&root).unwrap();
    let mut restored = terminal_sessions::TerminalSessions::default();
    restored.restore_descriptors(
        &root,
        serde_json::from_str(&serde_json::to_string(&snap).unwrap()).unwrap(),
    );
    assert_eq!(restored.group_id(&root, "Renamed"), Some(gid));
    assert_eq!(
        restored.sidebar_blocks(&root),
        [
            SidebarBlock::Saved(0),
            SidebarBlock::Group(other),
            SidebarBlock::Group(gid)
        ]
    );
    // A deleted/recreated group never reuses a stale ID, including across serialization.
    assert!(restored.dissolve_group(&root, "Renamed"));
    assert!(restored.create_group(&root, "Renamed"));
    assert_ne!(restored.group_id(&root, "Renamed"), Some(gid));
    assert!(restored.group(&root, gid).is_none());
    // Simulate the old on-disk format: only name, member rank and collapsed set.
    let mut legacy = terminal_sessions::RestorableGroup::default();
    let mut tab = snap.tabs[0].clone();
    tab.sidebar_group = Some("Legacy".into());
    legacy.tabs.push(tab);
    legacy.named_groups = vec!["Legacy".into(), "Old empty".into()];
    legacy.collapsed_groups.insert("Legacy".into());
    let mut migrated = terminal_sessions::TerminalSessions::default();
    migrated.restore_descriptors(&root, legacy);
    let id = migrated.group_id(&root, "Legacy").unwrap();
    assert!(migrated.group(&root, id).unwrap().collapsed);
    assert_eq!(migrated.group_names(&root), ["Legacy", "Old empty"]);
}

#[tokio::test]
#[cfg(unix)] // Fixture launches POSIX sh and emits a native Unix PTY title.
async fn agent_names_separate_identity_cli_and_dynamic_title_across_same_profile_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let root = terminal_sessions::TerminalSessions::root_key(dir.path());
    let mut app = fixture(&root);
    app.workspace_storage = None;
    app.config.terminal_persistence = forge_config::TerminalPersistence::Off;
    app.switch_desktop(desktop::Desktop::Agent);
    assert!(app.create_agent_group("Team"));
    let gid = app.terminals.group_id(&root, "Team").unwrap();

    let profile = embedded_terminal::shell::ShellProfile {
        id: "agent:codex".into(),
        name: "Codex".into(),
        is_agent: true,
        command: std::path::PathBuf::from("/bin/sh"),
        args: vec![
            "-c".into(),
            "printf '\\033]2;Refactor auth flow\\007'; sleep 30".into(),
        ],
        env: Default::default(),
        cwd: None,
    };
    app.shell_profiles = Some(vec![profile]);
    app.choose_group_agent_profile(root.clone(), gid, 0);
    let first = app.terminals.active.as_ref().unwrap().id;
    app.choose_group_agent_profile(root.clone(), gid, 0);
    let second = app.terminals.active.as_ref().unwrap().id;
    assert_ne!(first, second);

    let first_name = app.terminals.get(first).unwrap().display_title();
    let second_name = app.terminals.get(second).unwrap().display_title();
    assert_eq!(first_name, "Atlas");
    assert_eq!(second_name, "Nova");
    assert_eq!(app.terminals.get(first).unwrap().name, "Codex");
    assert_eq!(app.terminals.get(second).unwrap().name, "Codex");

    // Wait for the dynamic OSC title on the first Agent.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
    while app
        .terminals
        .get(first)
        .unwrap()
        .dynamic_task_title()
        .is_none()
    {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for OSC task title"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(
        app.terminals.get(first).unwrap().display_title(),
        "Atlas",
        "dynamic OSC title must not overwrite stable Agent name"
    );
    assert_eq!(
        app.terminals
            .get(first)
            .unwrap()
            .dynamic_task_title()
            .as_deref(),
        Some("Refactor auth flow")
    );

    // Duplicate rename in the same group is rejected; unique rename and reset work.
    assert!(!app.rename_agent_session(second, "atlas"));
    assert_eq!(app.terminals.get(second).unwrap().display_title(), "Nova");
    assert!(app.rename_agent_session(second, "Reviewer"));
    assert_eq!(
        app.terminals.get(second).unwrap().display_title(),
        "Reviewer"
    );
    assert!(app.rename_agent_session(second, ""));
    assert_eq!(app.terminals.get(second).unwrap().display_title(), "Nova");

    // Sidebar separates stable name, CLI type, and dynamic task title.
    let mut output = ratatui::Terminal::new(ratatui::backend::TestBackend::new(42, 20)).unwrap();
    output
        .draw(|f| draw_agent_sidebar(f, Rect::new(0, 0, 42, 20), &mut app, workspace_palette()))
        .unwrap();
    let buf = output.backend().buffer();
    let screen = (0..20)
        .map(|y| (0..42).map(|x| buf[(x, y)].symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(screen.contains("Atlas"), "{screen}");
    assert!(screen.contains("Nova"), "{screen}");
    assert!(screen.contains("Codex · Refactor auth"), "{screen}");

    // Session finder exposes stable name, CLI type, and dynamic task title.
    app.open_tools(tools::PanelKind::Sessions);
    let labels: Vec<&str> = app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .map(|r| r.label.as_str())
        .collect();
    assert!(
        labels.iter().any(|l| l.contains("Atlas")
            && l.contains("Codex")
            && l.contains("Refactor auth flow")),
        "{labels:?}"
    );
    assert!(
        labels
            .iter()
            .any(|l| l.contains("Nova") && l.contains("Codex")),
        "{labels:?}"
    );
}

#[tokio::test]
#[cfg(unix)] // Fixture launches and restarts POSIX sh.
async fn agent_name_restore_and_legacy_alias_compatibility() {
    let dir = tempfile::tempdir().unwrap();
    let root = terminal_sessions::TerminalSessions::root_key(dir.path());
    // Legacy snapshot JSON without agent_name preserves existing session_alias.
    let legacy_json = serde_json::json!({
        "tabs": [
            {
                "runtime_id": null,
                "context_binding": "unbound",
                "profile_id": "agent:codex",
                "sidebar_rank": 0,
                "sidebar_group": "Work",
                "session_alias": "Legacy Bot",
                "label": "Codex",
                "initial_cwd": root,
                "reported_cwd": null
            },
            {
                "runtime_id": null,
                "context_binding": "unbound",
                "profile_id": "agent:codex",
                "sidebar_rank": 1,
                "sidebar_group": "Work",
                "label": "Codex",
                "initial_cwd": root,
                "reported_cwd": null
            }
        ],
        "groups": [{"id": 1, "name": "Work", "rank": 0, "collapsed": false}],
        "next_group_id": 2
    });
    let restored: terminal_sessions::RestorableGroup = serde_json::from_value(legacy_json).unwrap();
    assert_eq!(restored.tabs[0].display_name(), "Legacy Bot");
    assert_eq!(restored.tabs[0].agent_name, None);
    assert_eq!(restored.tabs[1].display_name(), "Codex");

    // New snapshot preserves agent_name alongside optional user alias across round-trip.
    let mut app = fixture(&root);
    app.workspace_storage = None;
    app.config.terminal_persistence = forge_config::TerminalPersistence::Off;
    assert!(app.create_agent_group("Work"));
    let gid = app.terminals.group_id(&root, "Work").unwrap();
    let profile = embedded_terminal::shell::ShellProfile {
        id: "agent:codex".into(),
        name: "Codex".into(),
        is_agent: true,
        command: std::path::PathBuf::from("/bin/sh"),
        args: vec!["-c".into(), "sleep 30".into()],
        env: Default::default(),
        cwd: None,
    };
    app.shell_profiles = Some(vec![profile]);
    app.choose_group_agent_profile(root.clone(), gid, 0);
    let first = app.terminals.active.as_ref().unwrap().id;
    assert_eq!(app.terminals.get(first).unwrap().display_title(), "Atlas");

    // Duplicate allocates a fresh unique name; restart keeps the original name.
    app.apply_agent_context(first, false, ContextAction::DuplicateSession);
    let duplicate = app.terminals.active.as_ref().unwrap().id;
    assert_eq!(
        app.terminals.get(duplicate).unwrap().display_title(),
        "Nova"
    );

    let snap = app.terminals.snapshot_groups(false).remove(&root).unwrap();
    let roundtrip: terminal_sessions::RestorableGroup =
        serde_json::from_str(&serde_json::to_string(&snap).unwrap()).unwrap();
    let names: Vec<_> = roundtrip.tabs.iter().map(|t| t.display_name()).collect();
    assert!(
        names.contains(&"Atlas") && names.contains(&"Nova"),
        "{names:?}"
    );
}

#[tokio::test]
#[cfg(unix)] // Fixture launches POSIX sh sessions.
async fn agent_rename_keeps_names_unique_per_group_and_clear_restores_assigned_name() {
    let dir = tempfile::tempdir().unwrap();
    let root = terminal_sessions::TerminalSessions::root_key(dir.path());
    let mut app = fixture(&root);
    app.workspace_storage = None;
    app.config.terminal_persistence = forge_config::TerminalPersistence::Off;
    app.shell_profiles = Some(vec![embedded_terminal::shell::ShellProfile {
        id: "agent:codex".into(),
        name: "Codex".into(),
        is_agent: true,
        command: std::path::PathBuf::from("/bin/sh"),
        args: vec!["-c".into(), "sleep 30".into()],
        env: Default::default(),
        cwd: None,
    }]);
    assert!(app.create_agent_group("Work"));
    assert!(app.create_agent_group("Other"));
    let work = app.terminals.group_id(&root, "Work").unwrap();
    let other = app.terminals.group_id(&root, "Other").unwrap();
    let launch = |app: &mut App, group| {
        app.choose_group_agent_profile(root.clone(), group, 0);
        app.terminals.active.as_ref().unwrap().id
    };
    let first = launch(&mut app, work);
    let second = launch(&mut app, work);
    let title = |app: &App, id| app.terminals.get(id).unwrap().display_title();
    assert_eq!(
        (title(&app, first).as_str(), title(&app, second).as_str()),
        ("Atlas", "Nova")
    );

    // Case and slug variants of a peer's name are duplicates; another Group may reuse it.
    assert!(!app.rename_agent_session(second, "atlas"));
    assert!(!app.rename_agent_session(second, "ATLAS"));
    let elsewhere = launch(&mut app, other);
    assert_eq!(title(&app, elsewhere), "Atlas");
    assert!(app.rename_agent_session(elsewhere, "Nova"));

    // The assigned name is free again while the first Agent carries an alias.
    assert!(app.rename_agent_session(first, "Vega"));
    assert_eq!(title(&app, first), "Vega");
    let third = launch(&mut app, work);
    assert_eq!(title(&app, third), "Atlas");

    // Clearing must not recreate a duplicate of the Agent that took "Atlas".
    assert!(app.rename_agent_session(first, ""));
    let restored = title(&app, first);
    assert_ne!(restored, "Atlas");
    assert!(app.terminals.get(first).unwrap().session_alias.is_none());
    let names: Vec<_> = [first, second, third]
        .iter()
        .map(|id| title(&app, *id).to_lowercase())
        .collect();
    let unique: std::collections::BTreeSet<_> = names.iter().collect();
    assert_eq!(unique.len(), 3, "{names:?}");

    // With nobody else holding it, clearing returns to the original assigned name.
    assert!(app.rename_agent_session(third, "Rowan"));
    assert!(app.rename_agent_session(third, ""));
    assert_eq!(title(&app, third), "Atlas");
}

#[cfg(unix)]
fn group_codex_fixture(root: &Path, custom: bool) -> (App, u64, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let mut app = fixture(root);
    app.workspace_storage = None;
    app.config.terminal_persistence = forge_config::TerminalPersistence::Off;
    assert!(app.create_agent_group("Team"));
    let gid = app.terminals.group_id(root, "Team").unwrap();
    let mock = root.join("codex");
    let capture = root.join("launch-args");
    std::fs::write(&mock, r#"#!/bin/sh
if [ "$1" = app-server ]; then
    IFS= read -r req || exit 1
    sleep 3
    printf '%s\n' '{"id":1,"result":{}}'
    IFS= read -r req || exit 1
    IFS= read -r req || exit 1
    if [ "$CUSTOM" = yes ]; then
        printf '%s\n' '{"id":2,"result":{"config":{"developer_instructions":"private existing instructions"}}}'
    else
        printf '%s\n' '{"id":2,"result":{"config":{"developer_instructions":null}}}'
    fi
    exit 0
fi
printf '%s\n' "$@" > "$CAPTURE"
exec sleep 30
"#).unwrap();
    std::fs::set_permissions(&mock, std::fs::Permissions::from_mode(0o700)).unwrap();
    app.shell_profiles = Some(vec![embedded_terminal::shell::ShellProfile {
        id: "agent:codex".into(),
        name: "Codex".into(),
        is_agent: true,
        command: mock,
        args: vec![],
        env: [
            ("CAPTURE".into(), capture.to_str().unwrap().into()),
            ("CUSTOM".into(), if custom { "yes" } else { "no" }.into()),
        ]
        .into(),
        cwd: Some(root.to_owned()),
    }]);
    (app, gid, capture)
}

#[cfg(unix)]
fn await_group_probe(app: &mut App) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while !app.group_launch_is_ready() {
        assert!(
            std::time::Instant::now() < until,
            "Group probe did not finish"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    app.poll_group_launch();
}

#[cfg(unix)]
#[tokio::test]
async fn grouped_codex_preflight_is_nonblocking_and_passes_rules_only_at_launch() {
    let dir = tempfile::tempdir().unwrap();
    let root = terminal_sessions::TerminalSessions::root_key(dir.path());
    let (mut app, gid, capture) = group_codex_fixture(&root, false);
    let start = std::time::Instant::now();
    app.choose_group_agent_profile(root.clone(), gid, 0);
    assert!(
        start.elapsed() < std::time::Duration::from_secs(2),
        "slow app-server blocked UI"
    );
    assert!(app.group_launch_pending.is_some());
    assert!(app.terminals.agent_ids(&root).is_empty());
    assert!(!capture.exists());
    // Repeated click does not create a second launch.
    app.choose_group_agent_profile(root.clone(), gid, 0);
    await_group_probe(&mut app);
    assert!(app.group_launch_pending.is_none());
    assert!(app.group_launch_ready.is_none());
    assert_eq!(app.terminals.agent_ids(&root).len(), 1);
    let term = app.terminals.active.as_ref().unwrap();
    assert_eq!(term.context_binding.id(), Some(gid));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while !capture.exists() {
        assert!(
            std::time::Instant::now() < until,
            "native launch argv not recorded"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let args = std::fs::read_to_string(&capture).unwrap();
    let mut lines = args.lines();
    assert_eq!(lines.next(), Some("-c"));
    let value = lines
        .next()
        .unwrap()
        .strip_prefix("developer_instructions=")
        .unwrap();
    let instructions: String = serde_json::from_str(value).unwrap();
    assert!(instructions.contains("group catchup"));
    assert!(
        lines.next().is_none(),
        "must not include a user-message argument"
    );
    assert!(
        app.shell_profiles.as_ref().unwrap()[0].args.is_empty(),
        "saved profile changed"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn grouped_codex_preflight_never_launches_when_custom_or_original_group_changed() {
    let dir = tempfile::tempdir().unwrap();
    let root = terminal_sessions::TerminalSessions::root_key(dir.path());
    let (mut app, gid, capture) = group_codex_fixture(&root, true);
    app.choose_group_agent_profile(root.clone(), gid, 0);
    await_group_probe(&mut app);
    assert!(app.terminals.agent_ids(&root).is_empty());
    assert!(!capture.exists());
    assert!(app.session.status.contains("No Group Agent launched"));
    assert!(!app.session.status.contains("private existing instructions"));

    // A second successful probe must not launch if its original Group changed.
    app.shell_profiles.as_mut().unwrap()[0]
        .env
        .insert("CUSTOM".into(), "no".into());
    app.choose_group_agent_profile(root.clone(), gid, 0);
    assert!(app.rename_session_group("Team", "Changed"));
    await_group_probe(&mut app);
    assert!(app.terminals.agent_ids(&root).is_empty());
    assert!(!capture.exists());
    assert!(app.session.status.contains("canceled"));
}

#[cfg(unix)]
#[tokio::test]
async fn grouped_codex_preflight_rejects_profile_replacement_with_other_provider() {
    let dir = tempfile::tempdir().unwrap();
    let root = terminal_sessions::TerminalSessions::root_key(dir.path());
    let (mut app, gid, capture) = group_codex_fixture(&root, false);
    app.choose_group_agent_profile(root.clone(), gid, 0);
    // Profile discovery/configuration can be refreshed while the UI is live.
    let profile = &mut app.shell_profiles.as_mut().unwrap()[0];
    profile.id = "agent:other".into();
    profile.command = std::path::PathBuf::from("/bin/sh");
    profile.args = vec!["-c".into(), "sleep 30".into()];
    await_group_probe(&mut app);
    assert!(app.terminals.agent_ids(&root).is_empty());
    assert!(!capture.exists());
    assert!(app.session.status.contains("changed"));
}

#[cfg(unix)]
#[tokio::test]
async fn grouped_codex_preflight_preserves_new_dialog() {
    let dir = tempfile::tempdir().unwrap();
    let root = terminal_sessions::TerminalSessions::root_key(dir.path());
    let (mut app, gid, capture) = group_codex_fixture(&root, false);
    app.choose_group_agent_profile(root.clone(), gid, 0);
    app.session.help_open = true;
    await_group_probe(&mut app);
    assert!(app.session.help_open);
    assert!(app.terminals.agent_ids(&root).is_empty());
    assert!(!capture.exists());
    assert!(app.session.status.contains("dialog"));
}
