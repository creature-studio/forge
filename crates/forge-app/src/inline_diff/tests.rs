use super::*;

fn git(root: &Path, args: &[&str]) -> Vec<u8> {
    let output = std::process::Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn fixture(text: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q"]);
    // These fixtures assert exact LF bytes across staging and discard; do not
    // let the machine's Git for Windows checkout defaults rewrite them.
    git(dir.path(), &["config", "core.autocrlf", "false"]);
    let path = dir.path().join("sample.md");
    std::fs::write(&path, text).unwrap();
    git(dir.path(), &["add", "sample.md"]);
    (dir, path)
}

async fn load(root: &Path, path: &Path) -> Read {
    read(GitService::new(), root.to_owned(), path.to_owned(), None)
        .await
        .unwrap()
}

async fn app(root: &Path, path: &Path) -> App {
    let mut app = create_workspace_at(ColorMode::Ansi16, root.to_owned());
    app.files.pending_lists.clear();
    app.scm.pending_status = None;
    let read = load(root, path).await;
    app.preview_state.preview = Some(read.fresh.clone());
    app.preview_state.preview_loading = false;
    app.preview_state.preview_mode = PreviewMode::File;
    app.preview_state.markdown_code = true;
    app.session.focus = PaneFocus::Preview;
    if let PreviewContent::Text {
        lines,
        truncated,
        bytes_read,
    } = &read.fresh.content
    {
        app.preview_state.presentation.text_rows.ensure(
            &forge_theme::Theme::modern_ide(),
            lines,
            *truncated,
            *bytes_read,
            TextLang::Markdown,
            24,
        );
    }
    app.inline_diff.active = Some(read);
    app
}

#[tokio::test]
async fn real_git_added_deleted_replaced_and_no_writes() {
    for (before, after, expected) in [
        ("one\n", "one\nadded\n", vec![(2, Change::Added)]),
        (
            "one\ntwo\nthree\n",
            "one\nthree\n",
            vec![(2, Change::Deleted)],
        ),
        ("one\ntwo\n", "one\n", vec![(1, Change::Deleted)]),
        ("one\n", "", vec![(1, Change::Deleted)]),
        (
            "one\nold\n",
            "one\nnew\nextra\n",
            vec![(2, Change::Modified), (3, Change::Modified)],
        ),
        ("--old", "++new", vec![(1, Change::Modified)]),
    ] {
        let (dir, path) = fixture(before);
        std::fs::write(&path, after).unwrap();
        let status = git(dir.path(), &["status", "--porcelain=v1"]);
        let index = std::fs::read(dir.path().join(".git/index")).unwrap();
        let read = load(dir.path(), &path).await;
        assert_eq!(
            read.hunks
                .iter()
                .flat_map(|h| h.marks.clone())
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(std::fs::read(&path).unwrap(), after.as_bytes());
        assert_eq!(std::fs::read(dir.path().join(".git/index")).unwrap(), index);
        assert_eq!(git(dir.path(), &["status", "--porcelain=v1"]), status);
        assert!(!dir.path().join(".git/index.lock").exists());
    }
}

#[tokio::test]
async fn untracked_binary_large_and_cache_invalidation() {
    let (dir, path) = fixture("before\n");
    std::fs::write(&path, "after\n").unwrap();
    let first = load(dir.path(), &path).await;
    // A sentinel proves the unchanged key reuses the cache without a query.
    let reused = read(
        GitService::new(),
        dir.path().to_owned(),
        path.clone(),
        Some((first.key.clone(), Vec::new(), Vec::new())),
    )
    .await
    .unwrap();
    assert!(reused.hunks.is_empty());
    std::fs::write(&path, "changed again\n").unwrap();
    let next = read(
        GitService::new(),
        dir.path().to_owned(),
        path.clone(),
        Some((first.key.clone(), Vec::new(), Vec::new())),
    )
    .await
    .unwrap();
    assert_ne!(first.key, next.key);
    assert!(!next.hunks.is_empty());
    git(dir.path(), &["add", "sample.md"]);
    assert!(load(dir.path(), &path).await.hunks.is_empty());
    let untracked = dir.path().join("untracked.txt");
    std::fs::write(&untracked, "new\n").unwrap();
    assert!(load(dir.path(), &untracked).await.hunks.is_empty());
    std::fs::write(&path, [0, 1, 0, 2]).unwrap();
    assert!(
        read(GitService::new(), dir.path().to_owned(), path.clone(), None)
            .await
            .is_err()
    );
    std::fs::write(&path, vec![b'x'; PEEK_MAX_BYTES + 1]).unwrap();
    assert!(read(GitService::new(), dir.path().to_owned(), path, None)
        .await
        .is_err());
}

#[tokio::test]
async fn staged_and_unstaged_marks_are_both_visible_and_mapped() {
    let (dir, path) = fixture("one\ntwo\nthree\nfour\nfive\n");
    git(
        dir.path(),
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "base",
        ],
    );
    // First edit is staged, a second independent edit remains unstaged.
    std::fs::write(&path, "one\nSTAGED\nthree\nfour\nfive\n").unwrap();
    git(dir.path(), &["add", "sample.md"]);
    std::fs::write(&path, "INSERTED\none\nSTAGED\nthree\nfour\nWORKTREE\n").unwrap();
    let loaded = load(dir.path(), &path).await;
    assert!(
        loaded
            .staged_hunks
            .iter()
            .flat_map(|h| &h.marks)
            .any(|(n, c)| *n == 3 && *c == Change::Modified),
        "staged marks not mapped: {:?}",
        loaded
            .staged_hunks
            .iter()
            .flat_map(|h| h.marks.iter().map(|(n, _)| *n))
            .collect::<Vec<_>>()
    );
    assert!(loaded
        .hunks
        .iter()
        .flat_map(|h| &h.marks)
        .any(|(n, c)| *n == 1 && *c == Change::Added));
    let mut app = app(dir.path(), &path).await;
    let index = app.inline_active().unwrap().hunks.len();
    app.toggle_inline_hunk(index, None);
    assert_eq!(app.inline_diff.open, Some(index));
    assert!(matches!(
        App::selected_hunk(app.inline_active().unwrap(), index),
        Some((_, DiffSide::Staged))
    ));
    app.close_inline_peek();
    app.layout_state.geometry.preview_inner = Rect::new(10, 2, 46, 12);
    let line = app.inline_active().unwrap().staged_hunks[0].marks[0].0;
    let y = 2 + app.preview_state.presentation.text_rows.source_to_row(line) as u16;
    assert!(app.inline_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 10,
        row: y,
        modifiers: KeyModifiers::NONE,
    }));
    assert_eq!(app.inline_diff.open, Some(index));
    app.config.git.show_staged_gutter = false;
    app.close_inline_peek();
    assert!(!app.inline_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 10,
        row: y,
        modifiers: KeyModifiers::NONE,
    }));
    app.toggle_inline_peek();
    assert!(
        app.inline_diff.open.is_some_and(|i| i < index),
        "disabled staged layer must be skipped"
    );
}

#[tokio::test]
async fn staged_only_changes_have_gutter_marks() {
    let (dir, path) = fixture("one\ntwo\nthree\n");
    git(
        dir.path(),
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "base",
        ],
    );
    std::fs::write(&path, "one\nSTAGED\nthree\n").unwrap();
    git(dir.path(), &["add", "sample.md"]);
    let loaded = load(dir.path(), &path).await;
    assert!(loaded.hunks.is_empty());
    assert_eq!(loaded.staged_hunks[0].marks, [(2, Change::Modified)]);
}

#[tokio::test]
async fn multiple_hunks_and_git_display_preferences_keep_source_coordinates() {
    let original = (1..=40).map(|n| format!("line {n}\n")).collect::<String>();
    let (dir, path) = fixture(&original);
    git(dir.path(), &["config", "diff.suppressBlankEmpty", "true"]);
    git(dir.path(), &["config", "diff.outputIndicatorNew", ">"]);
    git(dir.path(), &["config", "diff.outputIndicatorOld", "<"]);
    std::fs::write(
        &path,
        original
            .replace("line 2\n", "中文第二行\n")
            .replace("line 35\n", "new 35\n"),
    )
    .unwrap();
    let mut app = app(dir.path(), &path).await;
    assert_eq!(app.inline_active().unwrap().hunks.len(), 2);
    assert_eq!(
        app.inline_active().unwrap().hunks[0].marks,
        [(2, Change::Modified)]
    );
    assert_eq!(
        app.inline_active().unwrap().hunks[1].marks,
        [(35, Change::Modified)]
    );
    app.preview_state.presentation.preview_scroll =
        app.preview_state.presentation.text_rows.source_to_row(30);
    app.toggle_inline_peek();
    assert_eq!(app.inline_diff.open, Some(1));
    assert!(app.inline_active().unwrap().hunks[1]
        .lines
        .iter()
        .any(|(kind, text)| *kind == DiffLineKind::Add && text == "+new 35"));
}

#[tokio::test]
async fn wrap_gutter_click_overlay_and_markdown_exclusion() {
    let (dir, path) = fixture("old\nsecond\nthird\n");
    std::fs::write(&path, format!("{}\nsecond\nthird\n", "中文".repeat(30))).unwrap();
    let mut app = app(dir.path(), &path).await;
    app.layout_state.geometry.preview_inner = Rect::new(10, 2, 24, 14);
    let second = app.preview_state.presentation.text_rows.source_to_row(2);
    assert!(second > 1);
    assert_eq!(
        app.preview_state
            .presentation
            .text_rows
            .source_line_at(second - 1),
        Some(1)
    );
    let click = |row| MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 11,
        row,
        modifiers: KeyModifiers::NONE,
    };
    app.handle_mouse_content(click(2));
    assert_eq!(app.inline_diff.open, Some(0));
    assert!(matches!(app.preview_state.preview_mode, PreviewMode::File));
    let backend = ratatui::backend::TestBackend::new(40, 20);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal
        .draw(|f| app.draw_inline_diff(f, app.layout_state.geometry.preview_inner))
        .unwrap();
    let buffer = terminal.backend().buffer();
    // Both layers overlap on a newly added (uncommitted) file. The staged
    // blue lane remains distinct from the vivid unstaged line-number tint.
    assert_eq!(buffer[(10, 2)].fg, Color::LightBlue);
    assert_eq!(buffer[(11, 2)].fg, Color::Yellow);
    assert_ne!(
        buffer[(10, 3)].fg,
        Color::LightBlue,
        "continuation must not be marked"
    );
    assert!(app.inline_diff.popup.width > 0);
    assert_eq!(
        app.preview_state.presentation.text_rows.source_to_row(2),
        second
    );
    let popup = app.inline_diff.popup;
    assert!(app.inline_mouse(MouseEvent {
        column: popup.x + 3,
        row: popup.y,
        ..click(2)
    }));
    assert!(
        app.inline_diff.open.is_some(),
        "heading is not a dismiss button"
    );
    assert!(app.inline_mouse(MouseEvent {
        column: popup.right() - 2,
        row: popup.y,
        ..click(2)
    }));
    assert!(app.inline_diff.open.is_none());
    app.handle_mouse_content(click(2));
    assert_eq!(app.inline_diff.open, Some(0));
    app.handle_mouse_content(click(2));
    assert!(app.inline_diff.open.is_none());
    assert!(
        !app.inline_mouse(click(3)),
        "wrapped continuation is not a gutter target"
    );
    app.handle_key(KeyEvent::new(KeyCode::F(7), KeyModifiers::NONE));
    assert_eq!(app.inline_diff.open, Some(0));
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.inline_diff.open.is_none());
    app.preview_state.markdown_code = false;
    assert!(app.inline_active().is_none());
    let mut rendered = false;
    terminal
        .draw(|f| {
            let before = f.buffer_mut().clone();
            app.draw_inline_diff(f, app.layout_state.geometry.preview_inner);
            rendered = before != *f.buffer_mut();
        })
        .unwrap();
    assert!(!rendered, "rendered Markdown buffer must remain unchanged");
    assert!(!app.inline_mouse(click(2)));
    app.preview_state.markdown_code = true;
    app.preview_state.preview_mode = PreviewMode::Diff;
    assert!(app.inline_active().is_none());
}

#[tokio::test]
async fn pending_result_guards_and_external_refresh() {
    let (dir, path) = fixture("old\n");
    std::fs::write(&path, "new\n").unwrap();
    let mut app = app(dir.path(), &path).await;
    for change_path in [true, false] {
        let expected = preview_hash(app.preview_state.preview.as_ref().unwrap()).unwrap();
        let read = load(dir.path(), &path).await;
        let handle = app
            .services
            .jobs
            .spawn(JobPriority::Low, None, async move { Ok(read) });
        app.inline_diff.pending = Some((path.clone(), expected, handle));
        app.inline_diff.active = None;
        let original = app.preview_state.preview.clone();
        if change_path {
            app.preview_state.preview.as_mut().unwrap().path = dir.path().join("other.md");
        } else {
            app.preview_state.preview =
                Some(forge_fs::preview_from_bytes(&path, b"other content\n", 14));
        }
        tokio::time::timeout(Duration::from_secs(3), async {
            while app.inline_diff.pending.is_some() {
                app.poll_inline_diff();
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(app.inline_diff.active.is_none());
        app.preview_state.preview = original;
    }
    std::fs::write(&path, "external edit\n").unwrap();
    app.inline_diff.checked = None;
    app.tick_inline_diff();
    tokio::time::timeout(Duration::from_secs(3), async {
        while app.inline_diff.pending.is_some() {
            app.poll_inline_diff();
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        preview_hash(app.preview_state.preview.as_ref().unwrap()),
        preview_hash(&load(dir.path(), &path).await.fresh)
    );
    assert!(app.inline_active().is_some());
    app.reset_inline_diff();
    assert!(app.inline_diff.active.is_none());
    assert!(app.inline_diff.pending.is_none());
}

#[tokio::test]
async fn overview_git_marks_cover_paged_files() {
    let before = (1..=650).map(|n| format!("line {n}\n")).collect::<String>();
    let (dir, path) = fixture(&before);
    let after = before.replacen("line 550\n", "line 550 changed\n", 1);
    std::fs::write(&path, &after).unwrap();
    let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
    app.files.pending_lists.clear();
    app.preview_state.preview = Some(forge_fs::preview_from_bytes(
        &path,
        after.as_bytes(),
        after.len() as u64,
    ));
    app.preview_state.preview_mode = PreviewMode::File;
    app.preview_state.preview_loading = false;
    app.preview_state.markdown_code = true;
    assert!(
        app.inline_path().is_some(),
        "paged files must support Git Change Peek"
    );
    app.tick_inline_diff();
    tokio::time::timeout(Duration::from_secs(5), async {
        while app.inline_diff.overview.pending.is_some() {
            app.poll_inline_diff();
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let (lines, marks) = app
        .overview_git_data()
        .expect("overview fetched independently");
    assert_eq!(lines, 650);
    assert!(marks
        .iter()
        .any(|&(line, color)| line == 550 && color == Color::Yellow));
    // The same 550th-line hunk must be accessible in the inline peek
    // after loading further preview pages, not merely shown on the ruler.
    tokio::time::timeout(Duration::from_secs(5), async {
        while app.inline_diff.pending.is_some() {
            app.poll_inline_diff();
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(app.inline_active().is_some());
    assert!(app
        .inline_active()
        .unwrap()
        .hunks
        .iter()
        .any(|h| h.marks.iter().any(|&(n, _)| n == 550)));

    let y = (550 - 1) * (30 - 1) / (lines - 1);
    assert_eq!(app.overview_click_target(y, 30), Some(550));
    assert_eq!(app.overview_click_target(0, 30), Some(1));
    // Keyboard navigation reaches the same mark as mouse ruler clicks,
    // including a source line that has not yet been loaded in Preview.
    app.config.show_overview_ruler = true;
    app.session.focus = PaneFocus::Preview;
    app.handle_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Down,
        crossterm::event::KeyModifiers::ALT,
    ));
    assert!(
        app.preview_state.navigation.pending_source_line == Some(550)
            || app.preview_state.navigation.pending_overview_line == Some(550),
        "keyboard mark jump must retain source line 550",
    );
    // A focus jump can target an unloaded line without losing its identity.
    app.preview_state.navigation.pending_overview_line = Some(550);
    assert!(app.preview_state.navigation.pending_source_line.is_none());
}

#[tokio::test]
async fn long_hunk_peek_aligns_with_selected_blame_line_and_clicked_gutter() {
    let original = (1..=110)
        .map(|n| format!("source {n:03}\n"))
        .collect::<String>();
    let (dir, path) = fixture(&original);
    git(
        dir.path(),
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "base",
        ],
    );
    let changed = (1..=110)
        .map(|n| {
            if (44..=70).contains(&n) {
                format!("changed {n:03}\n")
            } else {
                format!("source {n:03}\n")
            }
        })
        .collect::<String>();
    std::fs::write(&path, changed).unwrap();
    let mut app = app(dir.path(), &path).await;
    let region = Rect::new(10, 3, 77, 30);
    app.layout_state.geometry.preview_inner = region;
    let source_row = |app: &App, line| app.preview_state.presentation.text_rows.source_to_row(line);
    app.preview_state.presentation.preview_scroll = source_row(&app, 40);
    let target = 64;
    let scroll = app.preview_state.presentation.preview_scroll;
    app.blame.cursor = Some((path.clone(), source_row(&app, target), scroll));

    app.toggle_inline_peek();
    assert_eq!(app.inline_diff.open, Some(0));
    assert_eq!(app.inline_diff.anchor_line, Some(target));
    let offset = app.inline_diff.offset;
    let hunk = &app.inline_active().unwrap().hunks[0];
    assert!(offset > 5, "long hunk must not show its first diff lines");
    assert!(hunk
        .row_lines
        .iter()
        .skip(offset)
        .take(10)
        .any(|line| *line == Some(target)));

    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 40)).unwrap();
    terminal.draw(|f| app.draw_inline_diff(f, region)).unwrap();
    let popup = app.inline_diff.popup;
    assert!(
        popup.y > region.y + 6,
        "Peek must anchor near selected line, not line 44: {popup:?}"
    );
    let text = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();
    assert!(
        text.contains("changed 064"),
        "Peek omitted selected source line"
    );
    assert!(
        text.contains("Change 1/1"),
        "header must distinguish hunk from row offset"
    );

    app.close_inline_peek();
    app.blame.cursor = None;
    let click_row = region.y + (source_row(&app, 66) - scroll) as u16;
    assert!(app.inline_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: region.x + 2,
        row: click_row,
        modifiers: KeyModifiers::NONE,
    }));
    assert_eq!(app.inline_diff.anchor_line, Some(66));
    let offset = app.inline_diff.offset;
    let hunk = &app.inline_active().unwrap().hunks[0];
    assert!(hunk
        .row_lines
        .iter()
        .skip(offset)
        .take(10)
        .any(|line| *line == Some(66)));
    terminal.draw(|f| app.draw_inline_diff(f, region)).unwrap();
    assert!(app.inline_diff.popup.y > region.y + 6);
}

async fn finish_inline_write(app: &mut App) {
    for _ in 0..500 {
        if app.poll_pending_write() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("inline write did not finish");
}

#[tokio::test]
async fn peek_actions_stage_and_unstage_exact_hunk_and_reject_stale_discard() {
    let base = (1..=60).map(|i| format!("line {i}\n")).collect::<String>();
    let (dir, path) = fixture(&base);
    let root = dir.path();
    git(
        root,
        &[
            "-c",
            "user.name=Forge Test",
            "-c",
            "user.email=forge@example.invalid",
            "commit",
            "-qm",
            "base",
        ],
    );
    let edited = base
        .replace("line 4\n", "first edit\n")
        .replace("line 40\n", "second edit\n");
    std::fs::write(&path, &edited).unwrap();
    let mut a = app(root, &path).await;
    assert_eq!(a.inline_active().unwrap().hunks.len(), 2);
    a.toggle_inline_hunk(0, Some(4));
    a.perform_inline_action(peek_ui::Action::Next);
    assert_eq!(a.inline_diff.open, Some(1));
    assert_eq!(a.inline_diff.anchor_line, Some(40));
    a.perform_inline_action(peek_ui::Action::Previous);
    assert_eq!(a.inline_diff.open, Some(0));
    assert!(a.inline_action_key(KeyEvent::new(KeyCode::Char('+'), KeyModifiers::SHIFT)));
    finish_inline_write(&mut a).await;
    let staged = String::from_utf8(git(root, &["diff", "--cached"])).unwrap();
    assert!(
        staged.contains("first edit") && !staged.contains("second edit"),
        "{staged}"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);

    let mut a = app(root, &path).await;
    let staged_index = a.inline_active().unwrap().hunks.len();
    a.toggle_inline_hunk(staged_index, Some(4));
    a.perform_inline_action(peek_ui::Action::StageToggle);
    finish_inline_write(&mut a).await;
    assert!(git(root, &["diff", "--cached"]).is_empty());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);

    let mut a = app(root, &path).await;
    a.toggle_inline_hunk(0, Some(4));
    a.perform_inline_action(peek_ui::Action::Discard);
    let operation = match &a.tools.panel.as_ref().unwrap().kind {
        tools::PanelKind::Confirm(op) => op.clone(),
        _ => panic!("missing confirmation"),
    };
    assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
    let changed = edited.replace("first edit", "external edit");
    std::fs::write(&path, &changed).unwrap();
    a.start_tool_operation(operation, None);
    for _ in 0..500 {
        a.poll_tools();
        if a.tools.pending_task.is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(a.tools.pending_task.is_none());
    assert!(a
        .session
        .write_status
        .as_deref()
        .unwrap_or_default()
        .contains("Diff changed"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), changed);
    assert!(git(root, &["diff", "--cached"]).is_empty());

    let mut a = app(root, &path).await;
    a.toggle_inline_hunk(0, Some(4));
    a.perform_inline_action(peek_ui::Action::Discard);
    let operation = match &a.tools.panel.as_ref().unwrap().kind {
        tools::PanelKind::Confirm(op) => op.clone(),
        _ => panic!("missing confirmation"),
    };
    a.start_tool_operation(operation, None);
    for _ in 0..500 {
        a.poll_tools();
        if a.tools.pending_task.is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(a.tools.pending_task.is_none());
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        base.replace("line 40\n", "second edit\n")
    );
    assert!(git(root, &["diff", "--cached"]).is_empty());
}

#[tokio::test]
async fn peek_hover_uses_current_button_geometry_without_focus_or_git_writes() {
    let (dir, path) = fixture("old source\nsecond\nthird\n");
    std::fs::write(&path, "new source\nsecond\nthird\n").unwrap();
    let mut app = app(dir.path(), &path).await;
    let area = Rect::new(10, 2, 100, 30);
    app.layout_state.geometry.preview_inner = area;
    app.toggle_inline_hunk(0, Some(1));
    let before = git(dir.path(), &["diff", "--cached"]);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 35)).unwrap();
    term.draw(|f| app.draw_inline_diff(f, area)).unwrap();
    let popup = app.inline_diff.popup;
    let stage = (popup.x..popup.right())
        .find(|&x| term.backend().buffer()[(x, popup.y)].symbol() == "+")
        .unwrap();
    let discard = (popup.x..popup.right())
        .find(|&x| term.backend().buffer()[(x, popup.y)].symbol() == "↶")
        .unwrap();
    let normal = term.backend().buffer()[(stage, popup.y)].bg;
    let move_to = |column, row| MouseEvent {
        kind: MouseEventKind::Moved,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    let snapshot = |term: &ratatui::Terminal<ratatui::backend::TestBackend>| {
        term.backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect::<String>()
    };
    app.handle_mouse(move_to(stage, popup.y));
    term.draw(|f| app.draw_inline_diff(f, area)).unwrap();
    let hot = term.backend().buffer()[(stage, popup.y)].bg;
    assert_ne!(hot, normal);
    assert_eq!(term.backend().buffer()[(stage - 1, popup.y)].bg, hot);
    assert_eq!(term.backend().buffer()[(stage + 1, popup.y)].bg, hot);
    assert!(snapshot(&term).contains("Stage Change"));
    assert_eq!(app.session.focus, PaneFocus::Preview);
    assert_eq!(app.inline_diff.open, Some(0));
    assert!(app.scm.pending_write.is_none());
    assert!(app.tools.pending_task.is_none());

    app.handle_mouse(move_to(discard, popup.y));
    term.draw(|f| app.draw_inline_diff(f, area)).unwrap();
    assert_eq!(term.backend().buffer()[(stage, popup.y)].bg, normal);
    assert_ne!(term.backend().buffer()[(discard, popup.y)].bg, hot);
    assert!(snapshot(&term).contains("Discard Change"));
    assert!(app.tools.panel.is_none());

    app.handle_mouse(move_to(0, 0));
    term.draw(|f| app.draw_inline_diff(f, area)).unwrap();
    assert_eq!(term.backend().buffer()[(stage, popup.y)].bg, normal);
    assert!(!snapshot(&term).contains("Discard Change"));
    assert_eq!(git(dir.path(), &["diff", "--cached"]), before);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "new source\nsecond\nthird\n"
    );
}

#[tokio::test]
async fn nearby_changes_share_git_hunk_but_stage_unstage_independently() {
    let base = (1..=100).map(|i| format!("line {i}\n")).collect::<String>();
    let (dir, path) = fixture(&base);
    let root = dir.path();
    git(
        root,
        &[
            "-c",
            "user.name=Forge Test",
            "-c",
            "user.email=forge@example.invalid",
            "commit",
            "-qm",
            "base",
        ],
    );
    let first = base.replace("line 77\n", "line 77\nadded A\n");
    let edited = first.replace("line 83\n", "line 83\nadded B\n");
    std::fs::write(&path, &edited).unwrap();

    let mut a = app(root, &path).await;
    let read = a.inline_active().unwrap();
    assert_eq!(read.hunks.len(), 2);
    assert_eq!(read.hunks[0].diff.hunks().len(), 1);
    assert_eq!(read.hunks[0].review, read.hunks[1].review);
    assert!(!read.hunks[0]
        .lines
        .iter()
        .any(|(_, text)| text.contains("added B")));
    a.toggle_inline_hunk(0, Some(78));
    a.perform_inline_action(peek_ui::Action::StageToggle);
    finish_inline_write(&mut a).await;
    assert_eq!(
        String::from_utf8(git(root, &["show", ":sample.md"])).unwrap(),
        first
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);

    git(root, &["add", "sample.md"]);
    let mut a = app(root, &path).await;
    assert_eq!(a.inline_active().unwrap().staged_hunks.len(), 2);
    a.toggle_inline_hunk(0, Some(78));
    a.perform_inline_action(peek_ui::Action::StageToggle);
    finish_inline_write(&mut a).await;
    assert_eq!(
        String::from_utf8(git(root, &["show", ":sample.md"])).unwrap(),
        base.replace("line 83\n", "line 83\nadded B\n")
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
}

#[tokio::test]
async fn peek_mouse_rows_drag_and_control_select_only_original_patch_rows() {
    let base = "start\nend\n";
    let (dir, path) = fixture(base);
    let root = dir.path();
    git(
        root,
        &[
            "-c",
            "user.name=Forge Test",
            "-c",
            "user.email=forge@example.invalid",
            "commit",
            "-qm",
            "base",
        ],
    );
    let edited = "start\nA\nB\nC\nD\nend\n";
    std::fs::write(&path, edited).unwrap();
    let mut a = app(root, &path).await;
    let area = Rect::new(10, 2, 95, 25);
    a.layout_state.geometry.preview_inner = area;
    a.toggle_inline_hunk(0, Some(2));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, 30)).unwrap();
    term.draw(|f| a.draw_inline_diff(f, area)).unwrap();
    let popup = a.inline_diff.popup;
    let row = |text: &str| {
        a.inline_active().unwrap().hunks[0]
            .lines
            .iter()
            .position(|(_, t)| t == text)
            .unwrap()
    };
    let (ra, rb, rc, rd) = (row("+A"), row("+B"), row("+C"), row("+D"));
    let event = |kind, r: usize, modifiers| MouseEvent {
        kind,
        column: popup.x + 10,
        row: popup.y + 3 + r as u16,
        modifiers,
    };
    assert!(a.inline_mouse(event(
        MouseEventKind::Down(MouseButton::Left),
        ra,
        KeyModifiers::NONE
    )));
    assert!(a.inline_selection_continuation(event(
        MouseEventKind::Drag(MouseButton::Left),
        rb,
        KeyModifiers::NONE
    )));
    assert!(a.inline_selection_continuation(event(
        MouseEventKind::Up(MouseButton::Left),
        rb,
        KeyModifiers::NONE
    )));
    assert_eq!(a.inline_diff.selected_rows, HashSet::from([ra, rb]));
    assert!(a.inline_mouse(event(
        MouseEventKind::Down(MouseButton::Left),
        rd,
        KeyModifiers::CONTROL
    )));
    assert_eq!(a.inline_diff.selected_rows, HashSet::from([ra, rb, rd]));
    assert!(!a.inline_diff.selected_rows.contains(&rc));
    term.draw(|f| a.draw_inline_diff(f, area)).unwrap();
    let screen = term
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect::<String>();
    assert!(screen.contains("3 selected"));
    a.perform_inline_action(peek_ui::Action::StageToggle);
    finish_inline_write(&mut a).await;
    assert_eq!(
        String::from_utf8(git(root, &["show", ":sample.md"])).unwrap(),
        "start\nA\nB\nD\nend\n"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
}

#[tokio::test]
async fn adjacent_replacements_default_include_both_sides_and_discard_preserves_other_change() {
    let base = (1..=20).map(|i| format!("line {i}\n")).collect::<String>();
    let (dir, path) = fixture(&base);
    let root = dir.path();
    git(
        root,
        &[
            "-c",
            "user.name=Forge Test",
            "-c",
            "user.email=forge@example.invalid",
            "commit",
            "-qm",
            "base",
        ],
    );
    let first = base.replace("line 5\n", "first replacement\n");
    let edited = first.replace("line 9\n", "second replacement\n");
    std::fs::write(&path, &edited).unwrap();
    let mut a = app(root, &path).await;
    assert_eq!(a.inline_active().unwrap().hunks.len(), 2);
    assert_eq!(a.inline_active().unwrap().hunks[0].diff.hunks().len(), 1);
    a.toggle_inline_hunk(0, Some(5));
    a.perform_inline_action(peek_ui::Action::StageToggle);
    finish_inline_write(&mut a).await;
    assert_eq!(
        String::from_utf8(git(root, &["show", ":sample.md"])).unwrap(),
        first
    );
    git(root, &["reset", "-q", "HEAD", "--", "sample.md"]);
    let mut a = app(root, &path).await;
    a.toggle_inline_hunk(0, Some(5));
    a.perform_inline_action(peek_ui::Action::Discard);
    let operation = match &a.tools.panel.as_ref().unwrap().kind {
        tools::PanelKind::Confirm(op) => op.clone(),
        _ => panic!("missing confirmation"),
    };
    a.start_tool_operation(operation, None);
    for _ in 0..500 {
        a.poll_tools();
        if a.tools.pending_task.is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(a.tools.pending_task.is_none());
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        base.replace("line 9\n", "second replacement\n")
    );
    assert!(git(root, &["diff", "--cached"]).is_empty());
}
