use super::*;
use ratatui::layout::Rect;

/// Perturb layout and input ownership on an assembled workbench, rather than
/// only asserting the state-only helpers in isolation.
#[tokio::test]
async fn layout_and_terminal_perturbation_preserves_file_git_and_search_state() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
    let terminal_id = app.terminals.active.as_ref().expect("PTY").id;
    app.switch_desktop(crate::desktop::Desktop::Files);
    app.open_tools(PanelKind::Files);
    finish(&mut app).await;

    let root = app.files.root().to_path_buf();
    let selection = app.selected_entry().map(|e| e.path.clone());
    let branch = app.scm.branch.clone();
    let git_before = app.scm.status().as_ref().unwrap().entries().clone();
    let query = app.tools.panel.as_ref().unwrap().input.value().to_owned();
    let generation = app.tools.search_generation;
    let row_count = app.tools.panel.as_ref().unwrap().rows.len();
    let index = app.tools.file_index.as_ref().unwrap().clone();
    let preview = app.preview_state.preview.as_ref().map(|p| p.path.clone());
    let scroll = app.preview_state.presentation.preview_scroll;
    let bytes = std::fs::read(dir.path().join("a.rs")).unwrap();

    app.layout_state.geometry.window = Rect::new(0, 0, 120, 43);
    app.layout_state.geometry.activity = Rect::new(0, 0, 5, 43);
    app.layout_state.geometry.footer = Rect::new(0, 40, 120, 3);
    app.layout_state.resize_sidebar_at(60);
    app.layout_state.resize_terminal_at(20);
    app.layout_state.set_sidebar_visible(false);
    for (width, height) in [(60, 20), (160, 50)] {
        let _ = app
            .layout_state
            .plan(width, height, app.session.focus, true, false, 5);
    }
    assert_eq!(
        app.key_owner(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        input_router::KeyOwner::Tools
    );
    // F8 is owned by the open search modal, not the background terminal.
    app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
    assert_eq!(app.terminals.active.as_ref().unwrap().id, terminal_id);
    assert!(!app.terminals.active.as_ref().unwrap().is_visible());
    assert!(!app.agent_desktop());
    assert_eq!(app.files.root(), root);
    assert_eq!(app.selected_entry().map(|e| e.path.clone()), selection);
    assert_eq!(app.scm.branch, branch);
    assert_eq!(app.scm.status().as_ref().unwrap().entries(), &git_before);
    assert_eq!(app.tools.panel.as_ref().unwrap().input.value(), query);
    assert_eq!(app.tools.panel.as_ref().unwrap().rows.len(), row_count);
    assert_eq!(app.tools.search_generation, generation);
    assert!(Arc::ptr_eq(app.tools.file_index.as_ref().unwrap(), &index));
    assert_eq!(
        app.preview_state.preview.as_ref().map(|p| p.path.clone()),
        preview
    );
    assert_eq!(app.preview_state.presentation.preview_scroll, scroll);
    assert!(app.scm.pending_write.is_none());
    assert!(app.files.pending_lists.is_empty());
    assert_eq!(std::fs::read(dir.path().join("a.rs")).unwrap(), bytes);

    app.close_tools();
    app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
    assert!(app.agent_desktop());
    assert!(app.terminals.active.as_ref().unwrap().is_visible());
    assert_eq!(app.terminals.active.as_ref().unwrap().id, terminal_id);
    app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
    assert!(!app.agent_desktop());
    assert!(!app.terminals.active.as_ref().unwrap().is_visible());
    assert_eq!(app.scm.status().as_ref().unwrap().entries(), &git_before);
    assert_eq!(app.selected_entry().map(|e| e.path.clone()), selection);
    assert_eq!(
        app.preview_state.preview.as_ref().map(|p| p.path.clone()),
        preview
    );
}

#[tokio::test]
async fn search_cache_invalidation_preserves_workspace_git_layout_and_preview() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.open_tools(PanelKind::Files);
    finish(&mut app).await;
    app.close_tools();
    let root = app.files.root().to_path_buf();
    let selected = app.selected_entry().map(|e| e.path.clone());
    let branch = app.scm.branch.clone();
    let status = app.scm.status().as_ref().unwrap().entries().clone();
    let preview = app.preview_state.preview.as_ref().map(|p| p.path.clone());
    app.preview_state.presentation.preview_scroll = 13;
    app.layout_state.adjust_sidebar(-2);
    let width = app.layout_state.sidebar_width();
    app.invalidate_search_cache();
    assert!(app.tools.file_index.is_none());
    assert_eq!(app.files.root(), root);
    assert_eq!(app.selected_entry().map(|e| e.path.clone()), selected);
    assert_eq!(app.scm.branch, branch);
    assert_eq!(app.scm.status().as_ref().unwrap().entries(), &status);
    assert_eq!(
        app.preview_state.preview.as_ref().map(|p| p.path.clone()),
        preview
    );
    assert_eq!(app.preview_state.presentation.preview_scroll, 13);
    assert_eq!(app.layout_state.sidebar_width(), width);
}

#[tokio::test]
async fn transient_write_notice_expires_without_erasing_newer_context() {
    let (_dir, mut app) = fixture();
    app.session.status = "pushed: origin".into();
    app.session.write_status = Some("pushed: origin".into());
    app.session.notice_lease = Some((
        "pushed: origin".into(),
        "pushed: origin".into(),
        Instant::now() - Duration::from_secs(10),
    ));
    app.expire_write_notice();
    assert!(app.session.write_status.is_none());
    assert!(app.session.status.is_empty());

    app.session.status = "new operation running".into();
    app.session.write_status = Some("previous operation done".into());
    app.session.notice_lease = Some((
        "previous operation done".into(),
        "previous operation done".into(),
        Instant::now() - Duration::from_secs(10),
    ));
    app.expire_write_notice();
    assert!(app.session.write_status.is_none());
    assert_eq!(app.session.status, "new operation running");
}

#[tokio::test]
async fn current_branch_is_no_op_and_key_menu_has_file_local_actions_only() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.open_tools(PanelKind::Git(GitQuery::Branches));
    finish(&mut app).await;
    let branch = app.scm.branch.clone();
    let row = app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .position(|r| matches!(&r.value, RowValue::Git(it) if it.id == branch))
        .unwrap();
    app.tools.panel.as_mut().unwrap().selected = row;
    app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Git(GitQuery::Branches))
    ));
    assert!(app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .message
        .contains("Already on branch"));
    assert!(app.tools.pending_task.is_none());
    app.close_tools();

    app.files.selected = 0;
    app.layout_state.geometry.list_inner = Rect::new(0, 3, 42, 15);
    app.handle_key(KeyEvent::new(KeyCode::F(10), KeyModifiers::SHIFT));
    assert!(
        app.session.context_menu.is_some(),
        "Shift-F10 opens Files menu"
    );
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.session.context_menu.is_none());

    app.enter_git_sidebar();
    let index = app
        .scm_rows()
        .iter()
        .position(|r| matches!(r, ScmRow::Change { .. }))
        .unwrap();
    app.scm.scm_selected = index;
    app.handle_key(KeyEvent::new(KeyCode::Menu, KeyModifiers::NONE));
    let menu = app.session.context_menu.as_ref().expect("Git menu");
    let actions: Vec<_> = menu.items.iter().map(|i| i.action).collect();
    assert!(actions.contains(&ContextAction::Stage));
    assert!(!actions.contains(&ContextAction::Pull));
    assert!(!actions.contains(&ContextAction::Push));
    assert!(!actions.contains(&ContextAction::Commit));
}

#[test]
fn file_name_search_rows_do_not_claim_a_content_line_match() {
    let root = std::path::Path::new("/workspace");
    let file = search_row(
        root,
        forge_fs::workspace::SearchHit {
            path: root.join("src/worker.rs"),
            line: 1,
            text: String::new(),
            match_ranges: Vec::new(),
            first_column: 1,
            text_start: 0,
            score: 10,
            content: false,
        },
    );
    assert_eq!(file.label, "src/worker.rs");
    assert!(matches!(file.value, RowValue::File(_, 1)));
    let content = search_row(
        root,
        forge_fs::workspace::SearchHit {
            path: root.join("src/worker.rs"),
            line: 42,
            text: "the match".into(),
            match_ranges: Vec::new(),
            first_column: 1,
            text_start: 0,
            score: 0,
            content: true,
        },
    );
    assert_eq!(content.label, "src/worker.rs:42  the match");
    let empty_line = search_row(
        root,
        forge_fs::workspace::SearchHit {
            path: root.join("src/worker.rs"),
            line: 2,
            text: String::new(),
            match_ranges: Vec::new(),
            first_column: 1,
            text_start: 0,
            score: 0,
            content: true,
        },
    );
    assert_eq!(empty_line.label, "src/worker.rs:2  (empty line)");
}

#[tokio::test]
async fn worktree_switch_restores_per_workspace_directory_navigation() {
    let (dir, mut app) = fixture();
    let root = dir.path().to_path_buf();
    let other = tempfile::tempdir().unwrap();
    let other_root = other.path().join("linked");
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "audit-alt",
            other_root.to_str().unwrap(),
        ],
    );
    finish(&mut app).await;

    // Select a nested file in the original worktree, with a filter & scroll.
    app.files.expanded.insert(root.join("folder"));
    app.files.expanded.insert(root.join("folder/nested"));
    app.request_missing_expanded();
    finish(&mut app).await;
    let selected = root.join("folder/nested/b.rs");
    app.files.selected = app
        .files
        .visible
        .iter()
        .position(|r| r.entry.path == selected)
        .unwrap();
    app.files.scroll = 2;
    app.workspace_filter.show_hidden = true;

    app.switch_workspace(other_root.clone());
    finish(&mut app).await;
    assert_eq!(app.files.root(), other_root);
    assert!(app.files.expanded.is_empty());
    assert_eq!(app.files.selected, 0);
    assert!(app.tools.marks.is_empty());
    app.files.expanded.insert(other_root.join("folder"));
    app.request_missing_expanded();
    finish(&mut app).await;
    let alt_selected = other_root.join("folder/nested");
    app.files.selected = app
        .files
        .visible
        .iter()
        .position(|r| r.entry.path == alt_selected)
        .unwrap();
    app.files.scroll = 1;

    app.switch_workspace(root.clone());
    finish(&mut app).await;
    assert_eq!(app.selected_entry().unwrap().path, selected);
    assert!(app.files.expanded.contains(&root.join("folder/nested")));
    assert!(app.workspace_filter.show_hidden);
    assert!(app.files.scroll <= app.files.selected);
    app.switch_workspace(other_root.clone());
    finish(&mut app).await;
    assert_eq!(app.selected_entry().unwrap().path, alt_selected);
    assert!(app.files.expanded.contains(&other_root.join("folder")));
    // No state should bleed into a third newly visited worktree.
}

#[tokio::test]
async fn content_context_selection_cache_races_and_invalidation() {
    let (dir, mut app) = fixture();
    let a = dir.path().join("a.rs");
    let b = dir.path().join("outside.txt");
    std::fs::write(&a, "before\nneedle\nneedle\nafter").unwrap();
    std::fs::write(&b, "other needle").unwrap();
    app.open_tools(PanelKind::Content);
    app.tools.panel.as_mut().unwrap().input = tui_input::Input::new("needle".into());
    app.reload_tools();
    finish(&mut app).await;
    // Parallel streams preserve whichever hit arrived first; choose the first
    // sorted result explicitly before checking navigation.
    app.tools.panel.as_mut().unwrap().selected = 0;
    app.request_search_context();
    finish(&mut app).await;
    assert_eq!(app.tools.context_path.as_ref(), Some(&a));
    // A second hit in the same file uses the cached text even if disk changes.
    std::fs::write(&a, "fresh needle\nneedle\nneedle").unwrap();
    app.handle_tools_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert!(app.tools.pending_context.is_none());
    assert_eq!(
        app.tools
            .content_context
            .as_ref()
            .unwrap()
            .as_ref()
            .ok()
            .unwrap()
            .lines[0],
        "before"
    );
    app.handle_tools_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(app.tools.context_path.as_ref(), Some(&b));
    assert!(app.tools.content_context.is_none());
    // Replace an in-flight file read before polling its result.
    app.handle_tools_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    finish(&mut app).await;
    assert_eq!(app.tools.context_path.as_ref(), Some(&a));
    assert_eq!(
        app.tools
            .content_context
            .as_ref()
            .unwrap()
            .as_ref()
            .ok()
            .unwrap()
            .lines[0],
        "fresh needle"
    );
    std::fs::write(&a, "external needle\nneedle\nneedle").unwrap();
    app.invalidate_search_cache();
    finish(&mut app).await;
    assert_eq!(
        app.tools
            .content_context
            .as_ref()
            .unwrap()
            .as_ref()
            .ok()
            .unwrap()
            .lines[0],
        "external needle"
    );
    app.handle_tools_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.tools.context_path.is_none());
    assert!(app.tools.pending_context.is_none());
}

fn git(root: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn fixture() -> (tempfile::TempDir, App) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-qb", "main"]);
    // Git for Windows may default to core.autocrlf=true, which changes
    // line endings on checkout. Test file operations against exact bytes.
    git(root, &["config", "core.autocrlf", "false"]);
    git(root, &["config", "user.name", "Test"]);
    git(root, &["config", "user.email", "test@example.test"]);
    std::fs::create_dir_all(root.join("folder/nested")).unwrap();
    for path in ["a.rs", "folder/nested/b.rs", "outside.txt"] {
        std::fs::write(root.join(path), "base\n").unwrap();
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    for path in ["a.rs", "folder/nested/b.rs", "outside.txt"] {
        std::fs::write(root.join(path), "changed\n").unwrap();
    }
    let mut app = create_workspace_at(ColorMode::Ansi16, root.to_owned());
    app.scm
        .set_status(Some(app.services.git.status(root).unwrap()));
    (dir, app)
}

#[tokio::test]
async fn failed_remote_write_notifies_without_interrupting_workbench() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    let previous_focus = app.session.focus;
    let previous_owner = app.modal_owner();
    let handle = app
        .services
        .jobs
        .spawn(JobPriority::High, Some("git:write".into()), async {
            Err(GitWriteError::Command {
                op: "pull",
                code: 128,
                stderr: "You have unstaged changes.".into(),
            })
        });
    app.scm.pending_write = Some(PendingWrite {
        op: WriteOp::Sync,
        target: "repository".into(),
        handle,
    });
    tokio::time::timeout(Duration::from_secs(3), async {
        while app.scm.pending_write.is_some() {
            app.poll_pending_write();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(!app.session.toasts.is_empty());
    assert_eq!(app.modal_owner(), previous_owner);
    assert_eq!(app.session.focus, previous_focus);
    assert!(app.tools.panel.is_none());
    assert!(app.tools.remote_result.contains("unstaged changes"));
}

#[tokio::test]
async fn remote_sync_pushes_after_successful_pull_and_stops_on_divergence() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(
        root,
        &["init", "--bare", "--initial-branch=main", "remote.git"],
    );
    git(root, &["clone", "remote.git", "first"]);
    let first = root.join("first");
    git(&first, &["config", "user.name", "Forge Test"]);
    git(&first, &["config", "user.email", "forge@example.invalid"]);
    std::fs::write(first.join("base.txt"), "base").unwrap();
    git(&first, &["add", "."]);
    git(&first, &["commit", "-m", "base"]);
    git(&first, &["push", "-u", "origin", "main"]);
    git(root, &["clone", "remote.git", "second"]);
    let second = root.join("second");
    git(&second, &["config", "user.name", "Forge Test"]);
    git(&second, &["config", "user.email", "forge@example.invalid"]);
    let svc = forge_git::GitService::new();

    std::fs::write(first.join("first.txt"), "first").unwrap();
    git(&first, &["add", "."]);
    git(&first, &["commit", "-m", "first"]);
    svc.sync(&first).await.unwrap();
    let remote = root.join("remote.git");
    assert_eq!(
        git(&first, &["rev-parse", "HEAD"]),
        git(&remote, &["rev-parse", "main"])
    );

    // Reproduce stale tracking refs and a broken push URL. Fetch can succeed
    // although push cannot. Sync must not attempt a push in either case.
    let old_upstream = git(&second, &["rev-parse", "HEAD"]);
    git(
        &first,
        &[
            "update-ref",
            "refs/remotes/origin/main",
            old_upstream.trim(),
        ],
    );
    let bad_push_url = root.join("missing-push-target.git");
    let bad_push_url = bad_push_url.to_str().unwrap();
    git(&first, &["config", "remote.origin.pushurl", bad_push_url]);
    assert_eq!(svc.write.upstream_counts(&first).await.unwrap(), (0, 1));
    let result = svc.sync(&first).await.unwrap();
    assert!(result.contains("nothing to push"), "{result}");
    assert_eq!(svc.write.upstream_counts(&first).await.unwrap(), (0, 0));
    // Explicit no-rebase must override user's pull.rebase preference.
    git(&first, &["config", "pull.rebase", "true"]);
    std::fs::write(first.join("base.txt"), "unsaved worktree edit").unwrap();
    assert!(svc.sync(&first).await.unwrap().contains("nothing to push"));
    assert_eq!(
        std::fs::read_to_string(first.join("base.txt")).unwrap(),
        "unsaved worktree edit"
    );
    git(&first, &["restore", "base.txt"]);
    git(&first, &["config", "--unset", "remote.origin.pushurl"]);

    git(&second, &["config", "remote.origin.pushurl", bad_push_url]);
    assert!(svc.sync(&second).await.unwrap().contains("nothing to push"));
    assert!(second.join("first.txt").is_file());
    // An actual local commit must still trigger a push (and surface failures).
    std::fs::write(second.join("second.txt"), "second").unwrap();
    git(&second, &["add", "."]);
    git(&second, &["commit", "-m", "second"]);
    let err = svc.sync(&second).await.unwrap_err();
    assert!(matches!(
        err,
        forge_git::GitWriteError::Command { op: "push", .. }
    ));
    git(&second, &["config", "--unset", "remote.origin.pushurl"]);

    svc.sync(&second).await.unwrap();
    let before = git(&remote, &["rev-parse", "main"]);

    std::fs::write(first.join("diverged.txt"), "diverged").unwrap();
    git(&first, &["add", "."]);
    git(&first, &["commit", "-m", "diverged"]);
    let local = git(&first, &["rev-parse", "HEAD"]);
    let err = svc.sync(&first).await.unwrap_err();
    assert!(matches!(
        err,
        forge_git::GitWriteError::Command { op: "pull", .. }
    ));
    assert_eq!(git(&remote, &["rev-parse", "main"]), before);
    assert_eq!(git(&first, &["rev-parse", "HEAD"]), local);
}

async fn finish(app: &mut App) {
    tokio::time::timeout(Duration::from_secs(6), async {
        loop {
            app.poll_tools();
            app.poll_pending_list();
            app.poll_pending_status();
            app.poll_pending_preview();
            app.poll_pending_diff();
            app.poll_pending_write();
            app.flush_workspace_changes();
            app.try_reveal();
            if app.tools.pending_task.is_none()
                && app.tools.pending_read.is_none()
                && app.tools.pending_picker.is_none()
                && app.tools.pending_index.is_none()
                && app.tools.pending_context.is_none()
                && app.files.pending_lists.is_empty()
                && app.preview_state.pending_preview.is_none()
                && app.preview_state.pending_diff.is_none()
                && app.scm.pending_status.is_none()
                && app.scm.pending_write.is_none()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        app.tools
            .panel
            .as_ref()
            .is_none_or(|p| p.title != "Operation failed"),
        "{}",
        app.tools
            .panel
            .as_ref()
            .map(|p| p.detail.as_str())
            .unwrap_or_default()
    );
}

#[tokio::test]
async fn nested_prompt_and_confirmation_esc_return_one_level_at_a_time() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);

    // Previously the workspace directory prompt lost its Workspaces parent.
    app.open_tools(PanelKind::Workspaces);
    finish(&mut app).await;
    app.prompt(
        PromptAction::OpenWorkspace,
        "Open workspace",
        String::new(),
        "Path",
    );
    assert!(app.tools_has_parent());
    app.handle_tools_key(esc);
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Workspaces)
    ));
    app.handle_tools_key(esc);
    assert!(app.tools.panel.is_none());

    // A confirmation opened from an input form is also a genuine child.
    app.open_tools(PanelKind::Git(GitQuery::Branches));
    finish(&mut app).await;
    app.prompt(PromptAction::Branch, "New branch", String::new(), "Name");
    app.tools.panel.as_mut().unwrap().input =
        tui_input::Input::new("feature/preserve-draft".into());
    app.confirm(
        Operation::Git(GitAction::SwitchBranch("feature/preserve-draft".into())),
        "Do not execute".into(),
        None,
    );
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Confirm(_))
    ));
    app.handle_tools_key(esc);
    let prompt = app.tools.panel.as_ref().unwrap();
    assert!(matches!(
        prompt.kind,
        PanelKind::Prompt(PromptAction::Branch)
    ));
    assert_eq!(prompt.input.value(), "feature/preserve-draft");
    app.handle_tools_key(esc);
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Git(GitQuery::Branches))
    ));
    app.handle_tools_key(esc);
    assert!(app.tools.panel.is_none());
    assert!(!app.tools_has_parent());
}

/// Branch/Worktree dialogs are navigation children, not workspace exits.
/// These use a real temporary Git repository; Esc must never mutate refs or
/// remove worktree files.
#[tokio::test]
async fn git_workflow_remote_filter_cancel_and_confirm_tracking() {
    let (dir, mut app) = fixture();
    let root = dir.path();
    git(root, &["remote", "add", "origin", "."]);
    for name in ["feature", "other"] {
        git(
            root,
            &["update-ref", &format!("refs/remotes/origin/{name}"), "HEAD"],
        );
    }
    finish(&mut app).await;
    app.run_command(Command::Branches);
    finish(&mut app).await;
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    app.handle_tools_key(key(KeyCode::Char('R')));
    for c in "feat".chars() {
        app.handle_tools_key(key(KeyCode::Char(c)));
    }
    finish(&mut app).await;
    let panel = app.tools.panel.as_ref().unwrap();
    assert_eq!(panel.rows.len(), 1);
    assert!(panel.rows[0].label.contains("origin/feature"));
    app.handle_tools_key(key(KeyCode::Enter));
    finish(&mut app).await;
    app.handle_tools_key(key(KeyCode::Down));
    app.handle_tools_key(key(KeyCode::Enter));
    assert!(matches!(
        app.tools.panel.as_ref().unwrap().kind,
        PanelKind::Confirm(Operation::Git(GitAction::Execute(_)))
    ));
    app.handle_tools_key(key(KeyCode::Esc));
    assert!(!git(root, &["branch", "-vv"]).contains("origin/feature"));
    app.handle_tools_key(key(KeyCode::Enter));
    app.handle_tools_key(key(KeyCode::Enter));
    finish(&mut app).await;
    assert_eq!(
        git(root, &["rev-parse", "--abbrev-ref", "@{u}"]).trim(),
        "origin/feature"
    );
}

#[tokio::test]
async fn interactive_rebase_escape_restores_draft_before_explicit_confirmation() {
    let (dir, mut app) = fixture();
    let root = dir.path();
    git(root, &["commit", "-qam", "first"]);
    std::fs::write(root.join("a.rs"), "latest\n").unwrap();
    git(root, &["commit", "-qam", "second"]);
    let original = git(root, &["rev-parse", "HEAD"]);
    finish(&mut app).await;
    app.run_command(Command::History);
    finish(&mut app).await;
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    app.handle_tools_key(key(KeyCode::Down));
    app.handle_tools_key(key(KeyCode::Char('I')));
    finish(&mut app).await;
    for code in [
        KeyCode::Char('J'),
        KeyCode::Char('K'),
        KeyCode::Down,
        KeyCode::Char('f'),
        KeyCode::Enter,
    ] {
        app.handle_tools_key(key(code));
    }
    assert!(app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .detail
        .contains("Backup: recovery/"));
    app.handle_tools_key(key(KeyCode::Esc));
    let draft = app.tools.panel.as_ref().unwrap();
    assert!(draft.rows[1].label.starts_with("fixup"));
    assert_eq!(git(root, &["rev-parse", "HEAD"]), original);
    assert!(git(root, &["branch", "--list", "recovery/*"]).is_empty());
    for _ in 0..2 {
        app.handle_tools_key(key(KeyCode::Enter));
    }
    finish(&mut app).await;
    assert_eq!(git(root, &["log", "-1", "--format=%s"]).trim(), "first");
    assert_eq!(
        std::fs::read_to_string(root.join("a.rs")).unwrap(),
        "latest\n"
    );
}

#[tokio::test]
async fn git_workflow_conflict_opens_recovery_and_abort_restores_branch() {
    let (dir, mut app) = fixture();
    let root = dir.path();
    git(root, &["switch", "-qc", "feature"]);
    git(root, &["commit", "-qam", "feature"]);
    git(root, &["switch", "-q", "main"]);
    std::fs::write(root.join("a.rs"), "local\n").unwrap();
    git(root, &["commit", "-qam", "local"]);
    finish(&mut app).await;
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    app.run_command(Command::Branches);
    finish(&mut app).await;
    app.handle_tools_key(key(KeyCode::Home));
    app.handle_tools_key(key(KeyCode::Char('I')));
    finish(&mut app).await;
    assert!(app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .detail
        .contains("Target only: 1"));
    for _ in 0..2 {
        app.handle_tools_key(key(KeyCode::Enter));
    }
    finish(&mut app).await;
    let panel = app.tools.panel.as_ref().unwrap();
    assert!(matches!(panel.kind, PanelKind::Git(GitQuery::Operations)));
    assert!(panel.detail.contains("merge in progress"));
    assert!(panel.detail.contains("UU a.rs"));
    app.handle_tools_key(key(KeyCode::Char('C')));
    finish(&mut app).await;
    app.handle_tools_key(key(KeyCode::Char('V')));
    finish(&mut app).await;
    let panel = app.tools.panel.as_ref().unwrap();
    assert!(panel.detail.contains("Base → Ours"), "{}", panel.detail);
    assert!(panel.detail.contains("+local"));
    assert!(panel.detail.contains("Base → Theirs"));
    for _ in 0..2 {
        app.handle_tools_key(key(KeyCode::Esc));
        finish(&mut app).await;
    }
    assert!(matches!(
        app.tools.panel.as_ref().unwrap().kind,
        PanelKind::Git(GitQuery::Operations)
    ));
    app.handle_tools_key(key(KeyCode::End));
    for _ in 0..2 {
        app.handle_tools_key(key(KeyCode::Enter));
    }
    finish(&mut app).await;
    assert!(git(root, &["status", "--porcelain"]).is_empty());
    assert_eq!(
        std::fs::read_to_string(root.join("a.rs")).unwrap(),
        "local\n"
    );
}

#[tokio::test]
async fn branch_worktree_escape_returns_to_selected_parent_without_git_writes() {
    let (dir, mut app) = fixture();
    let root = dir.path();
    git(root, &["branch", "feature/testing"]);
    // Use an isolated owner so the linked worktree stays alive until the end.
    let linked_owner = tempfile::tempdir().unwrap();
    let other = linked_owner.path().join("linked");
    git(
        root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feature/worktree",
            other.to_str().unwrap(),
        ],
    );
    finish(&mut app).await;

    app.open_tools(PanelKind::Git(GitQuery::Branches));
    finish(&mut app).await;
    let feature_row = app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .position(|row| matches!(&row.value, RowValue::Git(item) if item.id == "feature/testing"))
        .expect("feature branch exists");
    app.tools.panel.as_mut().unwrap().selected = feature_row;

    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.handle_tools_key(enter);
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Confirm(Operation::Git(GitAction::SwitchBranch(
            _
        ))))
    ));
    app.handle_tools_key(esc);
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Git(GitQuery::Branches))
    ));
    assert_eq!(app.tools.panel.as_ref().unwrap().selected, feature_row);
    assert!(app.tools.after.is_none());
    assert_eq!(git(root, &["branch", "--show-current"]).trim(), "main");

    // Rename prompt and its cancel path preserve the selected branch.
    app.handle_tools_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Prompt(PromptAction::RenameBranch(_)))
    ));
    app.handle_tools_key(esc);
    assert_eq!(app.tools.panel.as_ref().unwrap().selected, feature_row);
    assert!(matches!(
        app.tools.panel.as_ref().unwrap().kind,
        PanelKind::Git(GitQuery::Branches)
    ));

    app.handle_tools_key(KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE));
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Confirm(Operation::Git(GitAction::DeleteBranch(
            _
        ))))
    ));
    app.handle_tools_key(esc);
    assert_eq!(app.tools.panel.as_ref().unwrap().selected, feature_row);
    assert!(git(root, &["branch", "--list", "feature/testing"]).contains("feature/testing"));

    app.handle_tools_key(KeyEvent::new(KeyCode::Char('D'), KeyModifiers::NONE));
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Git(GitQuery::BranchDiff(_)))
    ));
    app.handle_tools_key(esc);
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Git(GitQuery::Branches))
    ));
    assert_eq!(app.tools.panel.as_ref().unwrap().selected, feature_row);

    app.handle_tools_key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::NONE));
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Prompt(PromptAction::Branch))
    ));
    app.handle_tools_key(esc);
    assert_eq!(app.tools.panel.as_ref().unwrap().selected, feature_row);

    app.handle_tools_key(esc);
    assert!(app.tools.panel.is_none());

    app.open_tools(PanelKind::Git(GitQuery::Worktrees));
    finish(&mut app).await;
    let worktree_row = app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .position(|row| {
            matches!(&row.value, RowValue::Git(item)
                if Path::new(&item.id).canonicalize().ok() == other.canonicalize().ok())
        })
        .expect("linked worktree exists");
    app.tools.panel.as_mut().unwrap().selected = worktree_row;

    app.handle_tools_key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::NONE));
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Prompt(PromptAction::Worktree))
    ));
    app.handle_tools_key(esc);
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Git(GitQuery::Worktrees))
    ));
    assert_eq!(app.tools.panel.as_ref().unwrap().selected, worktree_row);

    app.handle_tools_key(KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE));
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Confirm(Operation::Git(
            GitAction::RemoveWorktree(_)
        )))
    ));
    app.handle_tools_key(esc);
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Git(GitQuery::Worktrees))
    ));
    assert_eq!(app.tools.panel.as_ref().unwrap().selected, worktree_row);
    assert!(other.exists(), "Esc must not remove a linked worktree");

    app.handle_tools_key(esc);
    assert!(app.tools.panel.is_none());
    git(root, &["worktree", "remove", other.to_str().unwrap()]);
}

#[tokio::test]
async fn branch_worktree_esc_restores_loading_parent_by_restarting_read() {
    let (_dir, mut app) = fixture();
    for (parent, key) in [
        (GitQuery::Branches, KeyCode::Char('A')),
        (GitQuery::Worktrees, KeyCode::Char('A')),
    ] {
        app.open_tools(PanelKind::Git(parent));
        assert_eq!(app.tools.panel.as_ref().unwrap().message, "Loading…");
        app.handle_tools_key(KeyEvent::new(key, KeyModifiers::NONE));
        assert!(matches!(
            app.tools.panel.as_ref().map(|p| &p.kind),
            Some(PanelKind::Prompt(_))
        ));
        app.handle_tools_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(
            app.tools.pending_read.is_some(),
            "return must restart cancelled list query"
        );
        finish(&mut app).await;
        assert!(
            !app.tools.panel.as_ref().unwrap().rows.is_empty(),
            "list remained empty after pending read was cancelled"
        );
        assert!(matches!(
            app.tools.panel.as_ref().unwrap().kind,
            PanelKind::Git(_)
        ));
        app.handle_tools_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    }
}

#[tokio::test]
async fn command_input_is_isolated_from_workspace_actions() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
    app.open_tools(PanelKind::Commands);
    for c in "qgsp".chars() {
        app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    assert!(!app.session.should_quit);
    assert!(app.scm.pending_write.is_none());
    assert_eq!(app.tools.panel.as_ref().unwrap().input.value(), "qgsp");
}

#[tokio::test]
async fn files_menu_creates_files_and_folders_in_clicked_directory_and_at_root() {
    let (dir, mut app) = fixture();
    let root = dir.path();
    finish(&mut app).await;
    for (action, name, directory) in [
        (ContextAction::NewFile, "new.txt", false),
        (ContextAction::NewDirectory, "new-dir", true),
    ] {
        let index = app
            .files
            .visible
            .iter()
            .position(|r| r.entry.path == root.join("folder"))
            .unwrap();
        app.open_file_context_menu(index, 2, 4);
        let menu = app.session.context_menu.as_ref().unwrap();
        assert!(menu.items.iter().any(|i| i.action == action));
        assert!(menu.items.iter().all(|i| !matches!(
            i.action,
            ContextAction::Stage
                | ContextAction::Unstage
                | ContextAction::StageFolder
                | ContextAction::UnstageFolder
        )));
        app.apply_context_action(action);
        assert_eq!(app.tools.panel.as_ref().unwrap().input.value(), "folder/");
        for c in name.chars() {
            app.handle_tools_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        finish(&mut app).await;
        assert_eq!(root.join("folder").join(name).is_dir(), directory);
        assert!(root.join("folder").join(name).exists());
        app.close_tools();
    }
    app.layout_state.geometry.list = ratatui::layout::Rect::new(0, 2, 30, 20);
    app.layout_state.geometry.list_inner = ratatui::layout::Rect::new(0, 3, 30, 19);
    app.handle_mouse_content(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: 3,
        row: 20,
        modifiers: KeyModifiers::NONE,
    });
    assert!(matches!(
        app.session.context_menu.as_ref().unwrap().target,
        ContextTarget::FileRoot { .. }
    ));
    app.apply_context_action(ContextAction::NewFile);
    assert_eq!(app.tools.panel.as_ref().unwrap().input.value(), "");
    for c in "root.txt".chars() {
        app.handle_tools_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    finish(&mut app).await;
    assert!(root.join("root.txt").is_file());
    // Creating alongside an existing file uses that file's containing folder.
    app.close_tools();
    app.reveal_file(root.join("folder/new.txt"), 1);
    finish(&mut app).await;
    let index = app
        .files
        .visible
        .iter()
        .position(|r| r.entry.path == root.join("folder/new.txt"))
        .unwrap();
    app.open_file_context_menu(index, 2, 4);
    app.apply_context_action(ContextAction::NewFile);
    assert_eq!(app.tools.panel.as_ref().unwrap().input.value(), "folder/");
}

#[tokio::test]
async fn clicked_file_operations_keep_exact_target_and_delete_requires_confirmation() {
    let (dir, mut app) = fixture();
    let root = dir.path();
    finish(&mut app).await;
    app.tools.marks.files.insert(root.join("outside.txt"));
    let index = app
        .files
        .visible
        .iter()
        .position(|r| r.entry.path == root.join("folder"))
        .unwrap();
    app.open_file_context_menu(index, 2, 4);
    app.apply_context_action(ContextAction::Copy);
    assert!(
        matches!(&app.tools.panel.as_ref().unwrap().kind,PanelKind::Prompt(PromptAction::Copy(paths)) if paths==&[root.join("folder")])
    );
    assert!(app.tools.marks.contains_file(&root.join("outside.txt")));
    app.close_tools();
    for (name, action) in [
        ("a.rs", ContextAction::DeleteFile),
        ("folder", ContextAction::DeleteDirectory),
    ] {
        let index = app
            .files
            .visible
            .iter()
            .position(|r| r.entry.path == root.join(name))
            .unwrap();
        app.open_file_context_menu(index, 2, 4);
        app.apply_context_action(action);
        assert!(
            matches!(&app.tools.panel.as_ref().unwrap().kind,PanelKind::Confirm(Operation::Files(FileOperation::Delete(paths))) if paths==&[root.join(name)])
        );
        app.handle_tools_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(root.join(name).exists());
        app.open_file_context_menu(index, 2, 4);
        app.apply_context_action(action);
        app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        finish(&mut app).await;
        assert!(!root.join(name).exists());
        assert!(root.join("outside.txt").exists());
        app.close_tools();
    }
}

#[tokio::test]
async fn files_tab_has_no_stage_commands_menus_or_shortcuts() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    app.tools.marks.files.insert(dir.path().join("a.rs"));
    for code in ['s', 'u'] {
        app.handle_key(KeyEvent::new(KeyCode::Char(code), KeyModifiers::NONE));
    }
    assert!(app.tools.pending_task.is_none());
    assert!(app.scm.pending_write.is_none());
    assert!(git(dir.path(), &["diff", "--cached"]).is_empty());
    assert!(app
        .context_shortcuts()
        .iter()
        .all(|s| s.key != "s" && s.key != "u"));
    app.open_tools(PanelKind::Commands);
    assert!(app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .all(|r| !matches!(
            r.value,
            RowValue::Command(Command::Stage | Command::Unstage | Command::Lines)
        )));
    app.close_tools();
    app.batch_stage(true);
    assert!(app.tools.pending_task.is_none());
    assert!(app.session.status.contains("Git tab"));
}

#[tokio::test]
async fn batch_stage_and_unstage_use_marked_paths_and_include_collapsed_children() {
    let (dir, mut app) = fixture();
    app.session.activity = ActivityTab::Git;
    let root = dir.path();
    for path in [root.join("a.rs"), root.join("folder")] {
        app.tools.marks.git.insert(GitMark {
            path,
            side: DiffSide::Unstaged,
        });
    }
    app.batch_stage(true);
    assert!(app.tools.pending_task.is_some());
    // A second write cannot cancel the batch job.
    app.request_commit("blocked".into());
    assert!(app.scm.pending_write.is_none());
    app.close_tools();
    app.open_tools(PanelKind::Commands);
    finish(&mut app).await;
    assert!(matches!(
        app.tools.panel.as_ref().unwrap().kind,
        PanelKind::Commands
    ));
    assert_eq!(
        git(root, &["diff", "--cached", "--name-only"]),
        "a.rs\nfolder/nested/b.rs\n"
    );
    for path in [root.join("a.rs"), root.join("folder")] {
        app.tools.marks.git.insert(GitMark {
            path,
            side: DiffSide::Staged,
        });
    }
    app.batch_stage(false);
    finish(&mut app).await;
    assert!(git(root, &["diff", "--cached", "--name-only"]).is_empty());
    assert_eq!(
        std::fs::read_to_string(root.join("folder/nested/b.rs"))
            .unwrap()
            .replace("\r\n", "\n"),
        "changed\n"
    );
}

#[tokio::test]
async fn deletion_requires_confirmation_and_cancel_preserves_files() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    app.tools.marks.files.insert(dir.path().join("folder"));
    app.run_command(Command::Delete);
    assert!(matches!(
        app.tools.panel.as_ref().unwrap().kind,
        PanelKind::Confirm(_)
    ));
    assert!(app.tools.pending_task.is_none());
    app.handle_tools_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(dir.path().join("folder/nested/b.rs").exists());
    app.run_command(Command::Delete);
    app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    finish(&mut app).await;
    assert!(!dir.path().join("folder").exists());
    assert!(dir.path().join("outside.txt").exists());
}

#[tokio::test]
async fn saved_file_invalidates_search_index_without_watcher() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    app.open_tools(PanelKind::Files);
    finish(&mut app).await;
    assert!(app.tools.file_index.is_some());
    app.close_tools();

    let path = dir.path().join("a.rs");
    std::fs::write(path, "saved content").unwrap();
    let target = dir.path().join("other.rs");
    app.navigation.request(target.clone(), 42, PaneFocus::List);
    app.on_workspace_change(workspace_changes::WorkspaceChange::FileSaved);
    assert!(app.tools.file_index.is_none());
    assert_eq!(
        app.navigation.take_for(&target),
        Some((42, PaneFocus::List))
    );
    finish(&mut app).await;
}

#[tokio::test]
async fn index_only_refresh_preserves_filename_cache_and_tree_jobs() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.open_tools(PanelKind::Files);
    finish(&mut app).await;
    let index = app.tools.file_index.as_ref().unwrap().clone();
    let listings = |app: &App| {
        app.files
            .pending_lists
            .iter()
            .map(|job| job.handle.id)
            .collect::<Vec<_>>()
    };
    let before = listings(&app);
    app.on_workspace_change(workspace_changes::WorkspaceChange::IndexWrite);
    let root = app.files.root();
    let git = auto_refresh::GitWatchPaths::resolve(root).unwrap();
    // The metadata watcher registers the resolved Git directory. On Windows
    // its canonical path is verbatim, unlike the TempDir input path.
    let git_dir = root.join(".git").canonicalize().unwrap();
    let event = notify::Event::new(notify::EventKind::Any)
        .add_path(git_dir.join("index.lock"))
        .add_path(git_dir.join("index"));
    let change = auto_refresh::watcher_change(root, Some(&git), None, &[event], false).unwrap();
    assert!(matches!(
        &change,
        workspace_changes::WorkspaceChange::External {
            git_metadata_changed: false,
            changed_paths,
            overflowed: false,
        } if changed_paths.is_empty()
    ));
    app.on_workspace_change(change);
    assert_eq!(listings(&app), before);
    assert!(app.scm.pending_status.is_some());
    assert!(Arc::ptr_eq(&index, app.tools.file_index.as_ref().unwrap()));
    assert!(app.tools.pending_index.is_none());
}

#[tokio::test]
async fn filename_queries_reuse_index_and_refresh_on_filesystem_changes() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    app.open_tools(PanelKind::Files);
    let enumeration = app.tools.pending_index.as_ref().unwrap().id;
    app.handle_tools_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
    assert_eq!(app.tools.pending_index.as_ref().unwrap().id, enumeration);
    assert!(app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .message
        .contains("Searching"));
    finish(&mut app).await;
    let index = app.tools.file_index.as_ref().unwrap().clone();
    app.tools.panel.as_mut().unwrap().input = tui_input::Input::new("b".into());
    app.reload_tools();
    assert!(app.tools.pending_index.is_none());
    finish(&mut app).await;
    assert!(Arc::ptr_eq(&index, app.tools.file_index.as_ref().unwrap()));
    assert!(app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .any(|row| row.label.contains("b.rs")));

    std::fs::write(dir.path().join("brand-new.rs"), "needle\n").unwrap();
    app.refresh_external_changes(false);
    assert!(app.tools.pending_index.is_some());
    finish(&mut app).await;
    assert!(!Arc::ptr_eq(&index, app.tools.file_index.as_ref().unwrap()));
    assert!(app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .any(|row| row.label.contains("brand-new.rs")));
    app.close_tools();
    app.open_tools(PanelKind::Files);
    assert!(
        app.tools.pending_index.is_none(),
        "completed cache survives close/reopen"
    );
    finish(&mut app).await;
    app.switch_workspace(dir.path().join("folder"));
    assert!(app.tools.panel.is_none());
    assert!(app.tools.file_index.is_none());
    finish(&mut app).await;
    app.open_tools(PanelKind::Files);
    finish(&mut app).await;
    assert!(app.tools.panel.as_ref().unwrap().rows.iter().all(|row| {
        matches!(&row.value, RowValue::File(path, _) if path.starts_with(dir.path().join("folder")))
    }));
}

#[tokio::test]
async fn search_query_paste_replaces_unicode_selection_in_one_generation() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.open_tools(PanelKind::Files);
    assert!(app.paste_search_query("src/甲乙 parser"));
    app.handle_tools_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
    for _ in 0..4 {
        app.handle_tools_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    }
    for _ in 0..2 {
        app.handle_tools_key(KeyEvent::new(KeyCode::Right, KeyModifiers::SHIFT));
    }
    assert_eq!(
        app.tools.panel.as_ref().unwrap().query_selection_chars(),
        Some(4..6)
    );
    let generation = app.tools.search_generation;
    assert!(app.paste_search_query("防火墙"));
    let panel = app.tools.panel.as_ref().unwrap();
    assert_eq!(panel.input.value(), "src/防火墙 parser");
    assert_eq!(panel.input.cursor(), 7);
    assert_eq!(app.tools.search_generation, generation + 1);
    app.handle_tools_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert_eq!(
        app.tools.panel.as_ref().unwrap().input.value(),
        "src/防火墙 parser"
    );
    app.handle_tools_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
    app.handle_tools_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert_eq!(app.tools.panel.as_ref().unwrap().input.value(), "");
    app.handle_tools_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL));
    assert_eq!(
        app.tools.panel.as_ref().unwrap().input.value(),
        "src/防火墙 parser"
    );
    app.handle_tools_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
    app.handle_tools_key(KeyEvent::new(KeyCode::Char('文'), KeyModifiers::NONE));
    assert_eq!(app.tools.panel.as_ref().unwrap().input.value(), "文");
}

#[tokio::test]
async fn workspace_query_modes_persist_but_remain_scoped_to_the_workspace() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.open_tools(PanelKind::Content);
    assert!(
        app.tools.pending_read.is_none(),
        "do not spawn a blank workspace scan"
    );
    app.handle_tools_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::ALT));
    app.handle_tools_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::ALT));
    app.paste_search_query("foo");
    app.close_tools();
    app.open_tools(PanelKind::Content);
    assert!(
        app.tools.panel.as_ref().unwrap().matcher.is_none(),
        "editing a query does not compile on the UI thread"
    );
    finish(&mut app).await;
    let panel = app.tools.panel.as_ref().unwrap();
    assert!(panel.match_case && panel.whole_word && !panel.regex);
    assert_eq!(panel.input.value(), "foo");
    assert!(!panel.matcher.as_ref().unwrap().ranges("foo").is_empty());
    assert!(panel
        .matcher
        .as_ref()
        .unwrap()
        .ranges("FOO foobar")
        .is_empty());
}

#[tokio::test]
async fn filename_debounce_coalesces_rapid_input_without_stale_results() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.open_tools(PanelKind::Files);
    finish(&mut app).await;
    let index = app.tools.file_index.as_ref().unwrap().clone();
    assert_eq!(app.tools.panel.as_ref().unwrap().rows.len(), 3);

    // Query generations must be replaced without ever showing stale hits.
    // Do not impose a minimum wall-clock latency on the cached file index.
    app.handle_tools_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
    let initial_job = app.tools.pending_read.as_ref().unwrap().id;
    assert!(app.tools.pending_read.is_some());
    assert_eq!(app.tools.panel.as_ref().unwrap().rows.len(), 0);

    // A second query within the debounce window cancels the first one.
    app.tools.panel.as_mut().unwrap().input = tui_input::Input::new("b".into());
    app.reload_tools();
    let final_job = app.tools.pending_read.as_ref().unwrap().id;
    assert_ne!(initial_job, final_job);
    assert_eq!(app.tools.pending_read.as_ref().unwrap().id, final_job);
    assert_eq!(app.tools.panel.as_ref().unwrap().rows.len(), 0);
    assert!(app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .message
        .contains("Searching"));

    finish(&mut app).await;
    let rows = &app.tools.panel.as_ref().unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert!(rows[0].label.contains("b.rs"));
    assert!(Arc::ptr_eq(&index, app.tools.file_index.as_ref().unwrap()));
    assert!(app.tools.panel.as_ref().unwrap().message.is_empty());
}

#[tokio::test]
async fn git_scope_changes_do_not_modify_raw_file_tree_or_open_document() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    app.files.selected = app
        .files
        .visible
        .iter()
        .position(|row| row.entry.path == dir.path().join("a.rs"))
        .unwrap();
    app.request_preview_for_selection();
    finish(&mut app).await;
    let raw = app.files.raw_listings().clone();
    let expanded = app.files.expanded.clone();
    let document = app.preview_state.preview.clone().unwrap();
    app.preview_state.presentation.preview_scroll = 12;
    let root = dir.path().to_owned();
    let snapshot = app.scm.status().clone().unwrap();
    app.apply_status_result(root.clone(), Ok(Ok(None)));
    assert_eq!(app.files.raw_listings(), &raw);
    assert_eq!(app.files.expanded, expanded);
    assert_eq!(app.preview_state.preview.as_ref(), Some(&document));
    assert_eq!(app.preview_state.presentation.preview_scroll, 12);
    app.workspace_filter.status = 1;
    app.rebuild_visible_preserving_selection();
    assert!(app.files.visible.is_empty());
    app.apply_status_result(root.clone(), Ok(Ok(Some(snapshot))));
    assert!(!app.files.visible.is_empty());
    assert_eq!(app.files.raw_listings(), &raw);
    assert_eq!(app.files.expanded, expanded);
    assert_eq!(app.preview_state.preview.as_ref(), Some(&document));
    assert_eq!(app.preview_state.presentation.preview_scroll, 12);
    assert!(app.files.pending_lists.is_empty());
}

#[tokio::test]
async fn sidebar_and_periodic_git_status_do_not_reset_unrelated_diff() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    app.enter_git_sidebar();
    finish(&mut app).await;
    let entry = app
        .selected_scm_entry()
        .cloned()
        .expect("working diff selected");
    assert!(app.preview_state.file_diff.is_some());
    app.preview_state.presentation.preview_scroll = 3;
    let before = app.scm.status().as_ref().unwrap().entries().clone();
    for visible in [false, true, false, true] {
        app.set_sidebar_visible(visible);
        assert!(app.scm.pending_status.is_none());
        assert_eq!(app.scm.status().as_ref().unwrap().entries(), &before);
    }
    app.session.focus = PaneFocus::Preview;
    app.tick_git_status_at(Instant::now() + Duration::from_secs(16));
    assert!(app.scm.pending_status.is_some());
    finish(&mut app).await;
    assert_eq!(app.preview_state.presentation.preview_scroll, 3);
    assert_eq!(app.session.focus, PaneFocus::Preview);
    assert_eq!(app.selected_scm_entry(), Some(&entry));
    std::fs::write(dir.path().join("000-new.txt"), "new").unwrap();
    app.tick_git_status_at(Instant::now() + Duration::from_secs(16));
    finish(&mut app).await;
    assert!(app
        .scm
        .status()
        .as_ref()
        .unwrap()
        .entries()
        .contains_key("000-new.txt"));
    assert_eq!(app.selected_scm_entry(), Some(&entry));
    assert_eq!(
        app.preview_state.file_diff.as_ref().unwrap().path,
        entry.path
    );
    assert_eq!(app.preview_state.presentation.preview_scroll, 3);
}

#[tokio::test]
async fn git_scope_changes_are_the_only_status_driven_search_invalidation() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    let root = dir.path().to_owned();
    let snapshot = app.scm.status().clone().unwrap();
    app.workspace_filter.status = 1;
    app.rebuild_visible_preserving_selection();
    app.open_tools(PanelKind::Files);
    finish(&mut app).await;
    assert!(!app.files.visible.is_empty());
    let generation = app.tools.search_generation;
    let index = app.tools.file_index.as_ref().unwrap().clone();
    app.apply_status_result(root.join("previous-root"), Ok(Ok(None)));
    app.apply_status_result(root.clone(), Err(JobError::Cancelled));
    app.apply_status_result(root.clone(), Ok(Ok(Some(snapshot))));
    assert_eq!(app.tools.search_generation, generation);
    assert!(Arc::ptr_eq(app.tools.file_index.as_ref().unwrap(), &index));
    assert!(!app.files.visible.is_empty());

    app.apply_status_result(root, Ok(Ok(None)));
    assert!(app.files.visible.is_empty());
    finish(&mut app).await;
    assert!(app.tools.panel.as_ref().unwrap().rows.is_empty());
    assert!(!Arc::ptr_eq(app.tools.file_index.as_ref().unwrap(), &index));
}

#[tokio::test]
async fn status_filtered_search_refreshes_after_the_new_git_snapshot_arrives() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    app.workspace_filter.status = 2;
    app.open_tools(PanelKind::Files);
    finish(&mut app).await;
    assert!(app.tools.panel.as_ref().unwrap().rows.is_empty());
    std::fs::write(dir.path().join("new-untracked.rs"), "new\n").unwrap();
    app.refresh_external_changes(false);
    finish(&mut app).await;
    let rows = &app.tools.panel.as_ref().unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert!(rows[0].label.contains("new-untracked.rs"));
}

#[tokio::test]
async fn content_debounce_retains_rows_then_latest_query_wins_and_regex_errors_show() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.workspace_filter.excluded = "custom".into();
    let options = app.search_options(true, false);
    assert!(options.excluded.contains("node_modules"));
    assert!(options.excluded.contains("custom"));
    app.open_tools(PanelKind::Content);
    app.tools.panel.as_mut().unwrap().input = tui_input::Input::new("changed".into());
    app.reload_tools();
    finish(&mut app).await;
    assert_eq!(app.tools.panel.as_ref().unwrap().rows.len(), 3);
    app.tools.panel.as_mut().unwrap().selected = 1;
    app.tools.panel.as_mut().unwrap().input = tui_input::Input::new("absent".into());
    app.reload_tools();
    tokio::time::sleep(Duration::from_millis(40)).await;
    app.poll_tools();
    assert!(
        app.tools.pending_read.is_some(),
        "real debounce has not elapsed"
    );
    assert!(
        app.tools.panel.as_ref().unwrap().rows.is_empty(),
        "stale hits must never be actionable during debounce"
    );
    assert_eq!(app.tools.panel.as_ref().unwrap().selected, 0);
    assert!(app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .message
        .contains("Searching"));
    app.tools.panel.as_mut().unwrap().input = tui_input::Input::new("changed".into());
    app.reload_tools();
    finish(&mut app).await;
    assert_eq!(app.tools.panel.as_ref().unwrap().rows.len(), 3);
    assert!(app.tools.panel.as_ref().unwrap().message.is_empty());
    app.tools.panel.as_mut().unwrap().input = tui_input::Input::new("[".into());
    app.handle_tools_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::ALT));
    finish(&mut app).await;
    assert!(app.tools.panel.as_ref().unwrap().regex);
    assert!(app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .message
        .starts_with("Invalid expression:"));
    app.handle_tools_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    app.poll_tools();
    assert!(app.tools.panel.is_none());
    assert!(app.tools.search_hits.is_none());
}

#[tokio::test]
async fn incremental_content_hits_show_searching_before_completion_and_modes_clear_rows() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.open_tools(PanelKind::Content);
    app.cancel_tool_read();
    let generation = app.tools.search_generation;
    let (tx, rx) = std::sync::mpsc::sync_channel(2);
    app.tools.search_hits = Some(Mutex::new(rx));
    app.tools.streamed = false;
    app.tools.panel.as_mut().unwrap().rows.push(ToolRow {
        label: "previous query".into(),
        value: RowValue::File(app.files.root().join("old"), 1),
    });
    tx.send((
        generation,
        forge_fs::workspace::SearchHit {
            path: app.files.root().join("new.rs"),
            line: 17,
            text: "current query".into(),
            match_ranges: Vec::new(),
            first_column: 1,
            text_start: 0,
            score: 0,
            content: true,
        },
    ))
    .unwrap();
    app.poll_tools();
    let panel = app.tools.panel.as_ref().unwrap();
    assert_eq!(panel.rows.len(), 1);
    assert!(panel.rows[0].label.contains("new.rs:17"));
    assert_eq!(panel.message, "Searching… 1 results");
    app.open_tools(PanelKind::Files);
    assert!(app.tools.panel.as_ref().unwrap().rows.is_empty());
    app.close_tools();
    assert!(app.tools.pending_index.is_none());
    assert!(app.tools.search_hits.is_none());
}

#[tokio::test]
async fn sorted_content_results_default_to_first_unless_user_selected_a_hit() {
    async fn settle_with_sorted_results(app: &mut App) {
        let root = app.files.root().to_path_buf();
        let generation = app.tools.search_generation;
        let hits = vec![
            search_row(
                &root,
                forge_fs::workspace::SearchHit {
                    path: root.join("a.rs"),
                    line: 1,
                    text: "first sorted hit".into(),
                    match_ranges: Vec::new(),
                    first_column: 1,
                    text_start: 0,
                    score: 0,
                    content: true,
                },
            ),
            search_row(
                &root,
                forge_fs::workspace::SearchHit {
                    path: root.join("outside.txt"),
                    line: 1,
                    text: "later sorted hit".into(),
                    match_ranges: Vec::new(),
                    first_column: 1,
                    text_start: 0,
                    score: 0,
                    content: true,
                },
            ),
        ];
        app.tools.pending_read = Some(app.services.jobs.spawn(
            JobPriority::High,
            None,
            async move {
                Ok(ReadReply {
                    generation: Some(generation),
                    history_has_older: false,
                    rows: hits,
                    detail: "2 results".into(),
                })
            },
        ));
        finish(app).await;
    }

    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.open_tools(PanelKind::Content);
    app.cancel_tool_read();
    let root = app.files.root().to_path_buf();
    // The first parallel worker returned outside.txt. The final sorted
    // response begins with a.rs: the automatic selection must move to it.
    {
        let panel = app.tools.panel.as_mut().unwrap();
        panel.rows = vec![
            ToolRow {
                label: "outside.txt:1 late result".into(),
                value: RowValue::File(root.join("outside.txt"), 1),
            },
            ToolRow {
                label: "a.rs:1 first result".into(),
                value: RowValue::File(root.join("a.rs"), 1),
            },
        ];
        panel.selected = 0;
        panel.search_selection_touched = false;
    }
    settle_with_sorted_results(&mut app).await;
    let panel = app.tools.panel.as_ref().unwrap();
    assert_eq!(
        panel.selected, 0,
        "automatic selection must choose sorted first hit"
    );
    assert!(panel.rows[0]
        .value
        .file_target()
        .is_some_and(|(p, _)| p.ends_with("a.rs")));

    // When the user moves during streaming, preserve the chosen file and
    // line through the final reorder, even if its numerical index changes.
    {
        let panel = app.tools.panel.as_mut().unwrap();
        panel.rows.swap(0, 1);
        panel.selected = 0;
        panel.search_selection_touched = false;
    }
    app.handle_tools_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert!(app.tools.panel.as_ref().unwrap().search_selection_touched);
    settle_with_sorted_results(&mut app).await;
    let panel = app.tools.panel.as_ref().unwrap();
    assert_eq!(panel.selected, 0);
    assert!(panel.rows[panel.selected]
        .value
        .file_target()
        .is_some_and(|(p, _)| p.ends_with("a.rs")));

    // A new query no longer preserves an explicit selection from the old one.
    app.tools.panel.as_mut().unwrap().input = tui_input::Input::new("new query".into());
    app.reload_tools();
    assert!(!app.tools.panel.as_ref().unwrap().search_selection_touched);
    app.close_tools();
}

#[tokio::test]
async fn stale_search_generations_cannot_publish_rows_or_status() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.open_tools(PanelKind::Content);
    app.cancel_tool_read();
    let old_generation = app.tools.search_generation.wrapping_sub(1);
    let (tx, rx) = std::sync::mpsc::sync_channel(2);
    tx.send((
        old_generation,
        forge_fs::workspace::SearchHit {
            path: app.files.root().join("stale.rs"),
            line: 12,
            text: "stale".into(),
            match_ranges: Vec::new(),
            first_column: 1,
            text_start: 0,
            score: 0,
            content: true,
        },
    ))
    .unwrap();
    app.tools.search_hits = Some(Mutex::new(rx));
    app.tools.pending_read = Some(
        app.services
            .jobs
            .spawn(JobPriority::High, None, async move {
                Ok(ReadReply {
                    generation: Some(old_generation),
                    history_has_older: false,
                    rows: Vec::new(),
                    detail: "stale result".into(),
                })
            }),
    );
    app.tools.panel.as_mut().unwrap().message = "Searching… newest query".into();
    finish(&mut app).await;
    let panel = app.tools.panel.as_ref().unwrap();
    assert!(panel.rows.is_empty());
    assert_eq!(panel.message, "Searching… newest query");
    assert!(!panel.detail.contains("stale result"));
}

#[tokio::test]
async fn search_jumps_to_nested_result_line_and_stale_results_are_cancelled() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    std::fs::write(dir.path().join("folder/nested/b.rs"), "one\ntwo\nneedle\n").unwrap();
    app.open_tools(PanelKind::Content);
    for c in "needle".chars() {
        app.handle_tools_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    finish(&mut app).await;
    assert_eq!(app.tools.panel.as_ref().unwrap().rows.len(), 1);
    app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    finish(&mut app).await;
    assert!(app.current_path().unwrap().ends_with("folder/nested/b.rs"));
    assert_eq!(app.preview_state.presentation.preview_scroll, 2);
    assert_eq!(app.session.focus, PaneFocus::Preview);
    app.open_tools(PanelKind::Files);
    app.close_tools();
    assert!(app.tools.pending_read.is_none());
    app.poll_tools();
    assert!(app.tools.panel.is_none());
}

#[tokio::test]
async fn filters_preserve_parent_paths_and_hide_build_and_git_metadata() {
    let (dir, mut app) = fixture();
    let root = dir.path();
    finish(&mut app).await;
    for path in [".hidden", "fresh.rs"] {
        std::fs::write(root.join(path), "new").unwrap();
    }
    std::fs::create_dir(root.join("target")).unwrap();
    app.request_list();
    app.request_status();
    finish(&mut app).await;
    assert!(app
        .files
        .visible
        .iter()
        .all(|r| r.entry.name != ".git" && r.entry.name != "target" && r.entry.name != ".hidden"));
    app.run_command(Command::Untracked);
    assert_eq!(app.files.visible.len(), 1);
    assert_eq!(app.files.visible[0].entry.name, "fresh.rs");
    app.run_command(Command::All);
    app.workspace_filter.extension = "rs".into();
    app.rebuild_visible();
    assert!(app
        .files
        .visible
        .iter()
        .all(|r| r.entry.kind == EntryKind::Directory
            || r.entry.path.extension().is_some_and(|e| e == "rs")));
}

#[tokio::test]
async fn git_marks_track_side_and_batch_stage_never_crosses_sides() {
    let (dir, mut app) = fixture();
    let root = dir.path();
    finish(&mut app).await;
    git(root, &["add", "a.rs"]);
    std::fs::write(root.join("a.rs"), "changed again\n").unwrap();
    app.request_status();
    finish(&mut app).await;
    app.enter_git_sidebar();
    finish(&mut app).await;

    let select = |app: &mut App, side: DiffSide| {
        let (u, s) = app.scm_slices();
        let index = app
            .scm_rows()
            .iter()
            .position(|row| {
                scm_entry(row, u, s).is_some_and(|entry| entry.path == "a.rs" && entry.side == side)
            })
            .unwrap();
        app.scm.scm_selected = index;
    };

    select(&mut app, DiffSide::Unstaged);
    app.toggle_mark();
    select(&mut app, DiffSide::Staged);
    app.toggle_mark();
    assert_eq!(app.tools.marks.len(), 2);
    assert!(app
        .tools
        .marks
        .contains_git(&root.join("a.rs"), DiffSide::Unstaged));
    assert!(app
        .tools
        .marks
        .contains_git(&root.join("a.rs"), DiffSide::Staged));
    let (u, s) = app.scm_slices();
    assert_eq!(
        app.scm_rows()
            .iter()
            .filter(|row| scm_entry(row, u, s).is_some_and(|entry| entry.path == "a.rs"))
            .count(),
        2
    );

    // A STAGED-only mark must not stage the worktree side.
    app.tools.marks.clear();
    select(&mut app, DiffSide::Staged);
    app.toggle_mark();
    app.batch_stage(true);
    assert!(app.tools.pending_task.is_none());
    assert!(app.session.status.contains("No unstaged selection"));
    assert_eq!(git(root, &["show", ":a.rs"]), "changed\n");

    // The explicit CHANGES mark stages the worktree snapshot.
    select(&mut app, DiffSide::Unstaged);
    app.toggle_mark();
    app.batch_stage(true);
    finish(&mut app).await;
    assert_eq!(git(root, &["show", ":a.rs"]), "changed again\n");

    // Keep both sides present, then prove a CHANGES-only mark cannot unstage.
    std::fs::write(root.join("a.rs"), "worktree after stage\n").unwrap();
    app.request_status();
    finish(&mut app).await;
    app.tools.marks.clear();
    select(&mut app, DiffSide::Unstaged);
    app.toggle_mark();
    app.batch_stage(false);
    assert!(app.tools.pending_task.is_none());
    assert_eq!(git(root, &["show", ":a.rs"]), "changed again\n");

    select(&mut app, DiffSide::Staged);
    app.toggle_mark();
    app.batch_stage(false);
    finish(&mut app).await;
    assert!(git(root, &["diff", "--cached", "--name-only"]).is_empty());
    assert_eq!(
        std::fs::read_to_string(root.join("a.rs")).unwrap(),
        "worktree after stage\n"
    );
}

#[tokio::test]
async fn filters_keep_selected_path_expansion_and_focus() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-qb", "main"]);
    git(root, &["config", "user.name", "Test"]);
    git(root, &["config", "user.email", "test@example.test"]);
    std::fs::create_dir_all(root.join("crates/forge-app/src")).unwrap();
    std::fs::create_dir_all(root.join("crates/forge-git-cli/src")).unwrap();
    std::fs::write(root.join("Cargo.toml"), "base\n").unwrap();
    std::fs::write(root.join("crates/forge-app/src/view.rs"), "base\n").unwrap();
    std::fs::write(root.join("crates/forge-git-cli/src/lib.rs"), "base\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    std::fs::write(root.join("crates/forge-app/src/view.rs"), "changed\n").unwrap();
    let mut app = create_workspace_at(ColorMode::Ansi16, root.to_owned());
    app.files.pending_lists.clear();
    app.scm.pending_status = None;
    app.scm
        .set_status(Some(app.services.git.status(root).unwrap()));
    app.reveal_file(root.join("crates/forge-app/src/view.rs"), 1);
    finish(&mut app).await;
    assert_eq!(
        app.selected_entry().unwrap().path,
        root.join("crates/forge-app/src/view.rs")
    );
    app.session.focus = PaneFocus::List;
    let expanded = app.files.expanded.clone();
    let scroll = app.files.scroll;

    app.run_command(Command::Modified);
    assert_eq!(
        app.selected_entry().unwrap().path,
        root.join("crates/forge-app/src/view.rs")
    );
    assert_eq!(app.files.expanded, expanded);
    assert_eq!(app.session.focus, PaneFocus::List);
    assert_eq!(app.files.scroll, scroll);

    app.run_command(Command::All);
    assert_eq!(
        app.selected_entry().unwrap().path,
        root.join("crates/forge-app/src/view.rs")
    );
    assert_eq!(app.files.expanded, expanded);
    assert_eq!(app.session.focus, PaneFocus::List);

    // A filtered-out selection falls back to its nearest visible ancestor,
    // not to whichever row happened to have the previous index.
    app.reveal_file(root.join("crates/forge-git-cli/src/lib.rs"), 1);
    finish(&mut app).await;
    app.session.focus = PaneFocus::List;
    let expanded = app.files.expanded.clone();
    app.run_command(Command::Modified);
    assert_eq!(app.selected_entry().unwrap().path, root.join("crates"));
    assert_eq!(app.files.expanded, expanded);
    assert_eq!(app.session.focus, PaneFocus::List);
}

#[tokio::test]
async fn editor_resume_restores_file_and_git_diff_locations() {
    for git_mode in [false, true] {
        let (dir, mut app) = fixture();
        finish(&mut app).await;
        if git_mode {
            app.enter_git_sidebar();
            app.navigation.request_diff_resume(DiffResume {
                path: "a.rs".into(),
                side: DiffSide::Unstaged,
                scroll: 1,
                focus: PaneFocus::Preview,
                hunk: Some(0),
            });
            app.request_status();
            finish(&mut app).await;
        } else {
            app.reveal_file(dir.path().join("folder/nested/b.rs"), 1);
            finish(&mut app).await;
        }
        app.session.focus = PaneFocus::Preview;
        app.preview_state.presentation.preview_scroll = 1;
        app.open_editor(app.current_path(), 2);
        let captured = EditorResume::capture(&mut app).unwrap();
        let mut resumed = captured.restore(ColorMode::Ansi16, Ok(()));
        finish(&mut resumed).await;
        assert_eq!(resumed.session.focus, PaneFocus::Preview);
        assert_eq!(
            resumed.preview_state.presentation.preview_scroll, 1,
            "git_mode={git_mode}"
        );
        if git_mode {
            assert_eq!(resumed.selected_scm_entry().unwrap().path, "a.rs");
            assert!(matches!(
                resumed.preview_state.preview_mode,
                PreviewMode::Diff
            ));
        } else {
            assert!(resumed
                .current_path()
                .unwrap()
                .ends_with("folder/nested/b.rs"));
        }
    }
}

#[tokio::test]
async fn sync_hotkeys_are_scoped_to_git_list_focus() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;

    // p/P must never initiate Git writes while browsing Files or reading
    // either Preview. No real pull/push command is issued by this test.
    for activity in [ActivityTab::Files, ActivityTab::Git] {
        for focus in [PaneFocus::List, PaneFocus::Preview] {
            app.session.activity = activity;
            app.session.focus = focus;
            let enabled = matches!((activity, focus), (ActivityTab::Git, PaneFocus::List));
            assert_eq!(app.git_sync_shortcut_enabled(), enabled);

            let advertised = app.context_shortcuts();
            for key in ["p", "P"] {
                assert_eq!(
                    advertised.iter().any(|shortcut| shortcut.key == key),
                    enabled,
                    "activity={activity:?}, focus={focus:?}, shortcut={key}"
                );
            }

            if !enabled {
                for key in ['p', 'P'] {
                    app.handle_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
                    assert!(app.scm.pending_write.is_none());
                    assert!(app.tools.pending_task.is_none());
                }
            }
        }
    }
}

#[tokio::test]
async fn preview_focus_keeps_file_tree_unmodified_for_list_only_keys() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    let directory = dir.path().join("folder");
    app.files.selected = app
        .files
        .visible
        .iter()
        .position(|row| row.entry.path == directory)
        .expect("folder is visible");
    let selected = app.files.selected;
    let expanded = app.files.expanded.clone();
    let visible = app.files.visible.len();
    app.session.focus = PaneFocus::Preview;

    for key in [KeyCode::Enter, KeyCode::Char('l'), KeyCode::Right] {
        app.handle_key(KeyEvent::new(key, KeyModifiers::NONE));
        assert_eq!(app.files.selected, selected);
        assert_eq!(app.files.expanded, expanded, "{key:?} expanded left tree");
        assert_eq!(app.files.visible.len(), visible);
        assert_eq!(app.session.focus, PaneFocus::Preview);
    }
    for key in [KeyCode::Char('v'), KeyCode::Char('V')] {
        app.handle_key(KeyEvent::new(key, KeyModifiers::NONE));
        assert!(app.tools.marks.is_empty(), "{key:?} selected left file");
    }
    let shortcuts = app.context_shortcuts();
    assert!(!shortcuts.iter().any(|s| s.key == "Enter" || s.key == "v"));

    // The same keys still work when the file tree actually owns focus.
    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    assert_eq!(app.session.focus, PaneFocus::List);
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.files.expanded.contains(&directory));
    app.handle_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
    assert_eq!(app.tools.marks.len(), 1);
}

#[tokio::test]
async fn preview_focus_does_not_change_git_sidebar_selection() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.enter_git_sidebar();
    app.scm.scm_selected = app
        .scm_rows()
        .iter()
        .position(|r| matches!(r, ScmRow::Change { .. }))
        .expect("git change row available");
    let selected = app.scm.scm_selected;
    let expanded = app.scm.expanded(StagingColumn::Unstaged).clone();
    app.session.focus = PaneFocus::Preview;
    for key in [
        KeyCode::Enter,
        KeyCode::Char('l'),
        KeyCode::Right,
        KeyCode::Char('v'),
        KeyCode::Char('V'),
    ] {
        app.handle_key(KeyEvent::new(key, KeyModifiers::NONE));
        assert_eq!(app.scm.scm_selected, selected);
        assert_eq!(app.scm.expanded(StagingColumn::Unstaged), &expanded);
        assert!(app.tools.marks.is_empty(), "{key:?} marked Git list");
        assert_eq!(app.session.focus, PaneFocus::Preview);
    }
    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    app.handle_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
    assert_eq!(app.tools.marks.len(), 1);
}

#[tokio::test]
async fn home_end_follow_preview_focus_without_moving_file_selection() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    let path = dir.path().join("a.rs");
    app.files.selected = app
        .files
        .visible
        .iter()
        .position(|row| row.entry.path == path)
        .expect("a.rs is visible");
    app.preview_state.preview = Some(Preview {
        path,
        content: PreviewContent::Text {
            lines: (0..30).map(|i| format!("line {i}")).collect(),
            truncated: false,
            bytes_read: 240,
        },
    });
    app.preview_state.preview_mode = PreviewMode::File;
    app.preview_state.preview_loading = false;
    app.layout_state.geometry.preview_inner.height = 5;
    let selected = app.files.selected;
    let expanded = app.files.expanded.clone();
    app.session.focus = PaneFocus::Preview;
    app.preview_state.presentation.preview_scroll = 12;

    app.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
    assert_eq!(app.session.focus, PaneFocus::Preview);
    assert_eq!(app.preview_state.presentation.preview_scroll, 0);
    assert_eq!(app.files.selected, selected);
    app.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
    assert_eq!(app.session.focus, PaneFocus::Preview);
    assert_eq!(app.preview_state.presentation.preview_scroll, 25);
    assert_eq!(app.files.selected, selected);
    assert_eq!(app.files.expanded, expanded);

    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    app.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
    assert_eq!(app.files.selected, 0);
    app.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
    assert_eq!(app.files.selected, app.files.visible.len() - 1);
    assert_eq!(app.session.focus, PaneFocus::List);
}

#[tokio::test]
async fn home_end_follow_git_diff_focus_without_moving_sidebar_selection() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.enter_git_sidebar();
    app.scm.scm_selected = app
        .scm_rows()
        .iter()
        .position(|row| matches!(row, ScmRow::Change { .. }))
        .expect("change is visible");
    app.request_diff_for_scm_selection();
    finish(&mut app).await;
    assert!(app.preview_state.file_diff.is_some());
    app.preview_state.set_test_diff_row_count(35);
    app.layout_state.geometry.preview_inner.height = 8;
    app.session.focus = PaneFocus::Preview;
    app.preview_state.presentation.preview_scroll = 15;
    let selected = app.scm.scm_selected;
    let expanded = app.scm.expanded(StagingColumn::Unstaged).clone();

    app.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
    assert_eq!(app.session.focus, PaneFocus::Preview);
    assert_eq!(app.preview_state.presentation.preview_scroll, 0);
    assert_eq!(app.scm.scm_selected, selected);
    app.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
    assert_eq!(app.session.focus, PaneFocus::Preview);
    assert_eq!(app.preview_state.presentation.preview_scroll, 27);
    assert_eq!(app.scm.scm_selected, selected);
    assert_eq!(app.scm.expanded(StagingColumn::Unstaged), &expanded);

    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    app.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
    assert_eq!(app.scm.scm_selected, 0);
    app.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
    assert_eq!(app.scm.scm_selected, app.scm_rows().len() - 1);
    assert_eq!(app.session.focus, PaneFocus::List);
}

#[tokio::test]
async fn mouse_wheel_scrolls_hovered_files_pane_without_changing_keyboard_focus() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.layout_state.geometry.list = Rect::new(0, 0, 20, 20);
    app.layout_state.geometry.preview = Rect::new(21, 0, 60, 20);
    app.layout_state.geometry.preview_inner = Rect::new(21, 0, 60, 5);
    let wheel = |kind, column| MouseEvent {
        kind,
        column,
        row: 5,
        modifiers: KeyModifiers::NONE,
    };
    let selected = app.files.selected;
    app.preview_state.preview = Some(Preview {
        path: app.files.root().join("a.rs"),
        content: PreviewContent::Text {
            lines: (0..35).map(|i| format!("line {i}")).collect(),
            truncated: false,
            bytes_read: 300,
        },
    });
    app.preview_state.preview_loading = false;
    app.session.focus = PaneFocus::List;

    // Hovered preview scrolls, but keyboard keys must still target Files.
    app.handle_mouse_content(wheel(MouseEventKind::ScrollDown, 30));
    assert_eq!(app.preview_state.presentation.preview_scroll, 3);
    assert_eq!(app.files.selected, selected);
    assert_eq!(app.session.focus, PaneFocus::List);
    app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
    assert_eq!(app.files.selected, selected + 1);

    // Wheel moves the Files viewport without moving the selected file;
    // keyboard focus remains on Preview (Tab still returns to Files).
    app.files.selected = 0;
    app.session.focus = PaneFocus::Preview;
    app.handle_mouse_content(wheel(MouseEventKind::ScrollDown, 5));
    assert_eq!(app.files.selected, 0);
    assert_eq!(app.files.scroll, 3.min(app.files.visible.len() - 1));
    assert!(!app.files.follow_selection);
    assert_eq!(app.session.focus, PaneFocus::Preview);
    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    assert_eq!(app.session.focus, PaneFocus::List);
    // Explicit mouse clicks retain their existing focus-changing semantics.
    app.session.focus = PaneFocus::Preview;
    app.handle_mouse_content(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 5,
        row: 5,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.session.focus, PaneFocus::List);
}

#[tokio::test]
async fn mouse_wheel_scrolls_hovered_git_pane_without_changing_keyboard_focus() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.enter_git_sidebar();
    finish(&mut app).await;
    app.layout_state.geometry.list = Rect::new(0, 0, 20, 20);
    app.layout_state.geometry.preview = Rect::new(21, 0, 60, 20);
    app.layout_state.geometry.preview_inner = Rect::new(21, 0, 60, 5);
    let wheel = |kind, column| MouseEvent {
        kind,
        column,
        row: 5,
        modifiers: KeyModifiers::NONE,
    };
    assert!(app.scm_rows().len() > 1);
    app.preview_state.set_test_diff_row_count(40);
    app.session.focus = PaneFocus::List;
    let selected = app.scm.scm_selected;

    // Wheel over Diff must not turn a subsequent Git shortcut into a hunk action.
    app.handle_mouse_content(wheel(MouseEventKind::ScrollDown, 30));
    assert_eq!(app.preview_state.presentation.preview_scroll, 3);
    assert_eq!(app.scm.scm_selected, selected);
    assert_eq!(app.session.focus, PaneFocus::List);
    assert!(app.git_sync_shortcut_enabled());

    // Wheel over the Git sidebar keeps Diff ownership and selection while
    // its tree viewport scrolls independently.
    app.scm.scm_selected = 0;
    app.session.focus = PaneFocus::Preview;
    app.handle_mouse_content(wheel(MouseEventKind::ScrollDown, 5));
    assert_eq!(app.scm.scm_selected, 0);
    assert_eq!(app.scm.scroll_scm, 3);
    assert!(!app.scm.follow_selection);
    assert_eq!(app.session.focus, PaneFocus::Preview);
    assert!(!app.git_sync_shortcut_enabled());
    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    assert_eq!(app.session.focus, PaneFocus::List);
}

#[tokio::test]
async fn history_escape_restores_each_parent_and_cancels_pending_child() {
    let (_dir, mut app) = fixture();
    for kind in [
        PanelKind::Git(GitQuery::History(None)),
        PanelKind::Git(GitQuery::HistoryPage {
            path: Some("a.rs".into()),
            skip: 200,
        }),
    ] {
        app.open_tools(kind);
        finish(&mut app).await;
        let panel = app.tools.panel.as_mut().unwrap();
        panel.selected = 7;
        panel.scroll = 13;
        panel.detail = "parent snapshot".into();
        let parent_kind = panel.kind.clone();
        app.activate_tool_row(
            parent_kind,
            RowValue::Git(GitItem {
                plan: None,
                id: "HEAD".into(),
                label: "commit".into(),
                path: None,
            }),
        );
        finish(&mut app).await;
        let panel = app.tools.panel.as_mut().unwrap();
        panel.scroll = 9;
        let value = panel.rows.first().unwrap().value.clone();
        app.activate_tool_row(PanelKind::Git(GitQuery::Commit("HEAD".into())), value);
        // Escape before the asynchronous diff has completed.
        app.handle_tools_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        finish(&mut app).await;
        let panel = app.tools.panel.as_ref().unwrap();
        assert!(matches!(panel.kind, PanelKind::Git(GitQuery::Commit(_))));
        assert_eq!(panel.scroll, 9);
        app.handle_tools_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        let panel = app.tools.panel.as_ref().unwrap();
        assert_eq!(panel.selected, 7);
        assert_eq!(panel.scroll, 13);
        assert_eq!(panel.detail, "parent snapshot");
        assert!(matches!(
            &panel.kind,
            PanelKind::Git(GitQuery::History(None))
                | PanelKind::Git(GitQuery::HistoryPage {
                    path: Some(_),
                    skip: 200
                })
        ));
        app.handle_tools_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.tools.panel.is_none());
        assert!(app.tools.history_parents.is_empty());
    }
}

#[tokio::test]
async fn history_filter_preserves_selection_and_can_recover_from_no_results() {
    let (dir, mut app) = fixture();
    git(dir.path(), &["commit", "-qam", "second"]);
    app.run_command(Command::History);
    finish(&mut app).await;
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    app.handle_tools_key(key(KeyCode::Char('/')));
    for c in "author:Test".chars() {
        app.handle_tools_key(key(KeyCode::Char(c)));
    }
    app.handle_tools_key(key(KeyCode::Enter));
    finish(&mut app).await;
    app.handle_tools_key(key(KeyCode::Down));
    app.handle_tools_key(key(KeyCode::Enter));
    finish(&mut app).await;
    app.handle_tools_key(key(KeyCode::Esc));
    let panel = app.tools.panel.as_ref().unwrap();
    assert_eq!(panel.selected, 1);
    assert!(panel.message.contains("author:Test"));
    app.handle_tools_key(key(KeyCode::Char('/')));
    let panel = app.tools.panel.as_mut().unwrap();
    assert_eq!(panel.input.value(), "author:Test");
    panel.input = tui_input::Input::new("sha:bad".into());
    app.handle_tools_key(key(KeyCode::Enter));
    let panel = app.tools.panel.as_mut().unwrap();
    assert!(panel.message.contains("SHA prefix"));
    panel.input = tui_input::Input::new("author:missing".into());
    app.handle_tools_key(key(KeyCode::Enter));
    finish(&mut app).await;
    assert!(app.tools.panel.as_ref().unwrap().rows.is_empty());
    app.handle_tools_key(key(KeyCode::Char('/')));
    app.tools.panel.as_mut().unwrap().input = tui_input::Input::default();
    app.handle_tools_key(key(KeyCode::Enter));
    finish(&mut app).await;
    assert_eq!(app.tools.panel.as_ref().unwrap().rows.len(), 2);
}

#[tokio::test]
async fn history_paging_stops_at_exact_boundary_and_preserves_file_scope() {
    let (dir, mut app) = fixture();
    let root = dir.path();
    // fixture has one commit; make exactly one full page.
    for _ in 1..200 {
        git(
            root,
            &[
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-qm",
                "page",
            ],
        );
    }
    app.open_tools(PanelKind::Git(GitQuery::History(None)));
    finish(&mut app).await;
    let panel = app.tools.panel.as_ref().unwrap();
    assert_eq!(panel.rows.len(), 200);
    assert!(!panel.history_has_older);
    assert!(panel.detail.contains("Commits 1–200"));
    app.handle_tools_key(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::NONE));
    assert!(app.tools.pending_read.is_none());
    git(
        root,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-qm",
            "201",
        ],
    );
    app.open_tools(PanelKind::Git(GitQuery::History(None)));
    finish(&mut app).await;
    assert!(app.tools.panel.as_ref().unwrap().history_has_older);
    app.handle_tools_key(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::NONE));
    app.handle_tools_key(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::NONE));
    finish(&mut app).await;
    let panel = app.tools.panel.as_ref().unwrap();
    assert_eq!(panel.rows.len(), 1);
    assert!(panel.detail.contains("Commits 201–201"));
    assert!(!panel.history_has_older);
    app.handle_tools_key(KeyEvent::new(KeyCode::Char('['), KeyModifiers::NONE));
    finish(&mut app).await;
    assert_eq!(app.tools.panel.as_ref().unwrap().rows.len(), 200);
    app.handle_tools_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    app.tools.panel.as_mut().unwrap().input = tui_input::Input::new("author:Test".into());
    app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    finish(&mut app).await;
    app.handle_tools_key(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::NONE));
    finish(&mut app).await;
    let panel = app.tools.panel.as_ref().unwrap();
    assert!(panel.message.contains("author:Test"));
    assert_eq!(panel.rows.len(), 1);
    assert!(panel.rows[0].label.contains("base"));
    for path in ["a.rs", "missing.rs"] {
        app.open_tools(PanelKind::Git(GitQuery::History(Some(path.into()))));
        finish(&mut app).await;
        let panel = app.tools.panel.as_ref().unwrap();
        assert!(!panel.history_has_older);
        if path == "missing.rs" {
            assert!(panel.detail.starts_with("No commits found"));
        }
        app.handle_tools_key(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::NONE));
        assert!(app.tools.pending_read.is_none());
    }
}

#[tokio::test]
async fn directory_navigation_preserves_file_preview_and_pending_reads() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    let select = |app: &mut App, path: &Path| {
        app.files.selected = app
            .files
            .visible
            .iter()
            .position(|r| r.entry.path == path)
            .unwrap();
        app.request_preview_for_selection();
    };
    let folder = dir.path().join("folder");
    // An initial directory selection leaves the viewer empty.
    app.preview_state.preview = None;
    select(&mut app, &folder);
    assert!(app.preview_state.pending_preview.is_none());
    assert!(app.preview_state.preview.is_none());
    // Selecting a folder while a file loads keeps that requested file.
    select(&mut app, &dir.path().join("a.rs"));
    select(&mut app, &folder);
    finish(&mut app).await;
    assert_eq!(
        app.preview_state.preview.as_ref().unwrap().path,
        dir.path().join("a.rs")
    );
    assert!(!app.preview_state.preview_loading);
    let previous = app.preview_state.preview.clone();
    app.preview_state.presentation.preview_scroll = 3;
    app.toggle_expand_at(app.files.selected);
    finish(&mut app).await;
    assert_eq!(app.preview_state.preview, previous);
    assert_eq!(app.preview_state.presentation.preview_scroll, 3);
    app.toggle_expand_at(app.files.selected);
    finish(&mut app).await;
    assert_eq!(app.preview_state.preview, previous);
    assert_eq!(app.preview_state.presentation.preview_scroll, 3);
    // Another file still replaces the viewer normally.
    select(&mut app, &dir.path().join("outside.txt"));
    finish(&mut app).await;
    assert_eq!(
        app.preview_state.preview.as_ref().unwrap().path,
        dir.path().join("outside.txt")
    );
}

#[tokio::test]
async fn git_folder_navigation_keeps_diff_and_scroll_including_pending_read() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.session.activity = ActivityTab::Git;
    let file = app
        .scm_rows()
        .iter()
        .position(|r| matches!(r, ScmRow::Change { .. }))
        .unwrap();
    app.scm.scm_selected = file;
    app.request_diff_for_scm_selection();
    // Move onto a folder before the file read completes.
    app.scm.scm_selected = app
        .scm_rows()
        .iter()
        .position(|r| matches!(r, ScmRow::Folder { .. }))
        .unwrap();
    app.request_diff_for_scm_selection();
    finish(&mut app).await;
    let path = app
        .preview_state
        .file_diff
        .as_ref()
        .expect("pending diff retained")
        .path
        .clone();
    app.preview_state.presentation.preview_scroll = 3;
    for _ in 0..2 {
        app.toggle_scm_expand_at(app.scm.scm_selected);
        app.request_diff_for_scm_selection();
        assert_eq!(app.preview_state.file_diff.as_ref().unwrap().path, path);
        assert_eq!(app.preview_state.presentation.preview_scroll, 3);
    }
    // Folder selection must not authorize a hunk operation on the retained file.
    assert!(app
        .stage_target(forge_ui::ContextAction::StageHunk)
        .is_err());
}

#[tokio::test]
async fn live_diff_line_rejects_old_side_and_stale_snapshot() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    app.enter_git_sidebar();
    finish(&mut app).await;
    let diff = app.preview_state.file_diff.as_ref().unwrap().clone();
    let target = dir.path().join(&diff.path);
    let original = std::fs::read(&target).unwrap();
    assert!(diff.full_new_lines.is_some());
    let area = Rect::new(30, 4, 80, 20);
    app.layout_state.geometry.preview_inner = area;
    app.preview_state.presentation.preview_scroll = 0;
    let point = (area.y..area.bottom())
        .find_map(|y| {
            let point = ratatui::layout::Position::new(85, y);
            app.preview_state
                .new_diff_line_at(area, point)
                .map(|line| (point, line))
        })
        .expect("rendered new-side source line");
    app.open_live_diff_line(ratatui::layout::Position::new(35, point.0.y));
    assert_eq!(app.session.activity, ActivityTab::Git);
    app.preview_state.diff_source = DiffSource::Working(DiffSide::Staged);
    app.open_live_diff_line(point.0);
    assert_eq!(app.session.activity, ActivityTab::Git);
    app.preview_state.diff_source = DiffSource::Working(DiffSide::Unstaged);
    std::fs::write(&target, "new content from external writer\n").unwrap();
    app.open_live_diff_line(point.0);
    assert_eq!(app.session.activity, ActivityTab::Git);
    assert!(app.session.status.contains("refresh Diff first"));
    std::fs::write(&target, &original).unwrap();
    app.open_live_diff_line(point.0);
    assert_eq!(app.session.activity, ActivityTab::Files);
    finish(&mut app).await;
    assert_eq!(app.preview_state.preview.as_ref().unwrap().path, target);
    assert_eq!(app.preview_state.presentation.preview_scroll, point.1 - 1);
    assert_eq!(std::fs::read(&target).unwrap(), original);
    assert!(app.scm.pending_write.is_none());
}

#[tokio::test]
async fn open_changed_file_switches_from_git_diff_to_files_view() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    app.enter_git_sidebar();
    let target = "folder/nested/b.rs";
    expand_ancestors_for_path(app.scm.expanded_mut(StagingColumn::Unstaged), target);
    let idx = app
        .scm_rows()
        .iter()
        .position(|row| {
            scm_entry(
                row,
                &app.scm.status().as_ref().unwrap().unstaged,
                &app.scm.status().as_ref().unwrap().staged,
            )
            .is_some_and(|e| e.path == target && e.side == DiffSide::Unstaged)
        })
        .unwrap();
    app.scm.scm_selected = idx;
    app.open_selected_worktree_file();
    assert_eq!(app.session.activity, ActivityTab::Files);
    finish(&mut app).await;
    assert_eq!(
        app.files.visible[app.files.selected].entry.path,
        dir.path().join(target)
    );
    assert_eq!(
        app.preview_state.preview.as_ref().unwrap().path,
        dir.path().join(target)
    );
    assert!(matches!(app.preview_state.preview_mode, PreviewMode::File));

    // Open File is an explicit navigation to Files, not a hidden back-stack
    // entry. Esc must never take the user back to Git or change pane focus.
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    app.handle_key(esc);
    assert_eq!(app.session.activity, ActivityTab::Files);
    assert_eq!(app.session.focus, PaneFocus::List);
    app.session.focus = PaneFocus::Preview;
    app.handle_key(esc);
    app.handle_key(esc);
    assert_eq!(app.session.activity, ActivityTab::Files);
    assert_eq!(app.session.focus, PaneFocus::Preview);
    assert_eq!(
        app.files.visible[app.files.selected].entry.path,
        dir.path().join(target)
    );
    // F1 focuses the tree; Tab is reserved for indentation in source editors.
    app.handle_key(KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE));
    assert_eq!(app.session.focus, PaneFocus::List);

    // Reopening the same loaded file must consume the reveal and focus
    // handoff instead of leaking it into an unrelated later preview.
    app.enter_git_sidebar();
    let reselected = app
        .scm_rows()
        .iter()
        .position(|row| {
            scm_entry(
                row,
                &app.scm.status().as_ref().unwrap().unstaged,
                &app.scm.status().as_ref().unwrap().staged,
            )
            .is_some_and(|entry| entry.path == target && entry.side == DiffSide::Unstaged)
        })
        .unwrap();
    app.scm.scm_selected = reselected;
    app.open_selected_worktree_file();
    assert!(!app.navigation.has_pending());
    assert_eq!(app.session.focus, PaneFocus::List);

    // A deleted tracked file must not be recreated or navigated to.
    app.enter_git_sidebar();
    std::fs::remove_file(dir.path().join(target)).unwrap();
    app.open_selected_worktree_file();
    assert_eq!(app.session.activity, ActivityTab::Git);
    assert!(app.session.status.contains("missing from this checkout"));
    assert!(!dir.path().join(target).exists());
}

#[tokio::test]
async fn workspace_mixed_tabs_bind_exact_git_side_and_write_only_target() {
    use crate::workspace_tabs::TabAction;
    let (dir, mut app) = fixture();
    let root = dir.path();
    git(root, &["add", "a.rs"]);
    std::fs::write(root.join("a.rs"), "second change\n").unwrap();
    finish(&mut app).await;
    app.scm
        .set_status(Some(app.services.git.status(root).unwrap()));
    app.reveal_file(root.join("a.rs"), 1);
    finish(&mut app).await;
    app.handle_workspace_tab_action(TabAction::Pin);
    let source = app.active_workspace_tab().unwrap();

    fn select_diff(app: &mut App, path: &str, side: DiffSide) {
        let column = if side == DiffSide::Staged {
            StagingColumn::Staged
        } else {
            StagingColumn::Unstaged
        };
        expand_ancestors_for_path(app.scm.expanded_mut(column), path);
        let rows = app.scm_rows();
        let (u, s) = app.scm_slices();
        app.scm.scm_selected = rows
            .iter()
            .position(|row| scm_entry(row, u, s).is_some_and(|e| e.path == path && e.side == side))
            .unwrap();
        app.request_diff_for_scm_selection();
    }

    app.enter_git_sidebar();
    select_diff(&mut app, "a.rs", DiffSide::Unstaged);
    finish(&mut app).await;
    app.handle_workspace_tab_action(TabAction::Pin);
    let unstaged = app.active_workspace_tab().unwrap();
    select_diff(&mut app, "a.rs", DiffSide::Staged);
    finish(&mut app).await;
    app.handle_workspace_tab_action(TabAction::Pin);
    let staged = app.active_workspace_tab().unwrap();
    assert_ne!(source, staged);
    assert_ne!(staged, unstaged);
    assert_eq!(app.workspace_tabs.tabs().len(), 3);

    select_diff(&mut app, "folder/nested/b.rs", DiffSide::Unstaged);
    finish(&mut app).await;
    app.handle_workspace_tab_action(TabAction::Activate(source));
    finish(&mut app).await;
    assert!(!app.in_git_sidebar());
    assert_eq!(app.workspace_document(), Some(root.join("a.rs").as_path()));

    app.handle_workspace_tab_action(TabAction::Activate(staged));
    finish(&mut app).await;
    assert_eq!(app.active_workspace_tab(), Some(staged));
    assert_eq!(app.selected_scm_entry().unwrap().side, DiffSide::Staged);
    assert!(app.stage_target(ContextAction::StageHunk).is_err());
    assert_eq!(
        app.stage_target(ContextAction::UnstageHunk).unwrap().path,
        PathBuf::from("a.rs")
    );

    app.handle_workspace_tab_action(TabAction::Activate(unstaged));
    finish(&mut app).await;
    assert_eq!(app.active_workspace_tab(), Some(unstaged));
    assert_eq!(app.selected_scm_entry().unwrap().side, DiffSide::Unstaged);
    assert!(app.stage_target(ContextAction::UnstageHunk).is_err());
    assert_eq!(
        app.stage_target(ContextAction::StageHunk).unwrap().path,
        PathBuf::from("a.rs")
    );

    let neighbor = git(root, &["diff", "--", "folder/nested/b.rs"]);
    app.request_hunk_write(true);
    finish(&mut app).await;
    assert!(git(root, &["diff", "--", "a.rs"]).is_empty());
    assert!(git(root, &["diff", "--cached", "--", "a.rs"]).contains("second change"));
    assert_eq!(git(root, &["diff", "--", "folder/nested/b.rs"]), neighbor);
    assert!(git(root, &["diff", "--cached", "--", "folder/nested/b.rs"]).is_empty());

    app.handle_workspace_tab_action(TabAction::Activate(source));
    finish(&mut app).await;
    app.handle_workspace_tab_action(TabAction::Activate(unstaged));
    assert!(app
        .session
        .status
        .contains("no longer has unstaged changes"));
    assert_eq!(app.active_workspace_tab(), Some(source));
    assert!(!app.in_git_sidebar());
}

#[tokio::test]
async fn open_file_reveals_cold_nested_directory_through_filters_and_keeps_tree_focused() {
    let (dir, mut app) = fixture();
    let root = dir.path();
    finish(&mut app).await;

    // Only the root is cached; children must be asynchronously listed.
    app.files.test_listings_mut().retain(|path, _| path == root);
    app.files.expanded.clear();
    app.rebuild_visible();
    app.files
        .restore_workspace_anchor(Some((root.join("outside.txt"), 50)));
    app.files.scroll = 25;
    // This user filter normally hides the changed .rs file.
    app.workspace_filter.extension = "txt".into();
    app.layout_state.geometry.list_inner = Rect::new(0, 3, 29, 9);

    app.enter_git_sidebar();
    let target = "folder/nested/b.rs";
    expand_ancestors_for_path(app.scm.expanded_mut(StagingColumn::Unstaged), target);
    let idx = app
        .scm_rows()
        .iter()
        .position(|row| {
            scm_entry(
                row,
                &app.scm.status().as_ref().unwrap().unstaged,
                &app.scm.status().as_ref().unwrap().staged,
            )
            .is_some_and(|entry| entry.path == target && entry.side == DiffSide::Unstaged)
        })
        .unwrap();
    app.scm.scm_selected = idx;
    app.open_selected_worktree_file();
    finish(&mut app).await;

    assert!(app.files.expanded.contains(&root.join("folder")));
    assert!(app.files.expanded.contains(&root.join("folder/nested")));
    let expected = root.join(target);
    assert_eq!(app.selected_entry().unwrap().path, expected);
    assert!(app
        .files
        .visible
        .iter()
        .any(|r| r.entry.path == root.join("folder/nested") && r.expanded));
    assert!(app.files.scroll <= app.files.selected);
    assert!(app.files.selected < app.files.scroll + 9);
    assert_eq!(app.preview_state.preview.as_ref().unwrap().path, expected);
    assert_eq!(app.session.activity, ActivityTab::Files);
    assert_eq!(app.session.focus, PaneFocus::List);
    assert_eq!(app.workspace_filter.extension, "txt");
    assert_eq!(app.files.revealed_path(), Some(expected.as_path()));
    assert!(app.files.refresh_anchor_path().is_none());
}

#[tokio::test]
async fn open_file_from_narrowed_worktree_re_roots_to_reach_external_repository_file() {
    let (dir, mut app) = fixture();
    let root = dir.path();
    finish(&mut app).await;

    app.switch_workspace(root.join("folder"));
    finish(&mut app).await;
    assert_eq!(app.files.root(), root.join("folder"));
    app.enter_git_sidebar();
    expand_ancestors_for_path(app.scm.expanded_mut(StagingColumn::Unstaged), "a.rs");
    let idx = app
        .scm_rows()
        .iter()
        .position(|row| {
            scm_entry(
                row,
                &app.scm.status().as_ref().unwrap().unstaged,
                &app.scm.status().as_ref().unwrap().staged,
            )
            .is_some_and(|entry| entry.path == "a.rs" && entry.side == DiffSide::Unstaged)
        })
        .unwrap();
    app.scm.scm_selected = idx;
    app.open_selected_worktree_file();
    finish(&mut app).await;
    assert_eq!(app.files.root(), root);
    assert_eq!(app.selected_entry().unwrap().path, root.join("a.rs"));
    assert_eq!(
        app.preview_state.preview.as_ref().unwrap().path,
        root.join("a.rs")
    );
    assert_eq!(app.session.focus, PaneFocus::List);
}

#[tokio::test]
async fn stale_git_status_from_previous_folder_in_same_repo_is_ignored() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    let old_root = dir.path().to_path_buf();
    let new_root = old_root.join("folder");
    let old_snapshot = app.services.git.status(&old_root).unwrap();
    assert_eq!(old_snapshot.repo_root, old_root);

    app.switch_workspace(new_root.clone());
    // Even though the repository root contains the new workspace, its
    // previous root-specific snapshot must not overwrite the new view.
    assert!(app.scm.status().is_none());
    app.apply_status_result(old_root.clone(), Ok(Ok(Some(old_snapshot))));
    assert!(
        app.scm.status().is_none(),
        "old status leaked across workspace roots"
    );
    assert!(app.scm.branch.is_empty());

    // The old no-repository/error result must also be ignored.
    app.apply_status_result(old_root.clone(), Ok(Ok(None)));
    assert!(app.scm.status().is_none());

    finish(&mut app).await;
    let new_snapshot = app
        .scm
        .status()
        .clone()
        .expect("new workspace never loaded status");
    let new_branch = app.scm.branch.clone();
    assert_eq!(app.files.root(), new_root);
    // Late responses must not reset a successfully loaded new snapshot.
    app.apply_status_result(old_root.clone(), Ok(Ok(None)));
    assert_eq!(
        app.scm.status().as_ref().unwrap().repo_root,
        new_snapshot.repo_root
    );
    assert_eq!(app.scm.branch, new_branch);
    app.apply_status_result(
        old_root,
        Ok(Err(GitReadError::Status("outdated worker error".into()))),
    );
    assert_eq!(
        app.scm.status().as_ref().unwrap().repo_root,
        new_snapshot.repo_root
    );
    assert_eq!(app.scm.branch, new_branch);
}

#[tokio::test]
async fn directory_listing_deduplicates_pending_paths_and_refresh_replaces_generation() {
    let (dir, mut app) = fixture();
    let root = dir.path().to_path_buf();
    // The workspace starts with an initial listing already in flight.
    assert_eq!(
        app.files
            .pending_lists
            .iter()
            .filter(|p| p.path == root)
            .count(),
        1
    );
    let first_id = app.files.pending_lists[0].handle.id;
    app.request_dir(root.clone());
    app.request_missing_expanded();
    assert_eq!(
        app.files
            .pending_lists
            .iter()
            .filter(|p| p.path == root)
            .count(),
        1,
        "repeated requests must not fan out duplicate directory reads"
    );
    assert_eq!(app.files.pending_lists[0].handle.id, first_id);
    app.refresh_tree_in_place();
    assert_eq!(app.files.pending_lists.len(), 1);
    assert_ne!(app.files.pending_lists[0].handle.id, first_id);
    let second_id = app.files.pending_lists[0].handle.id;
    app.refresh_tree_in_place();
    assert_eq!(app.files.pending_lists.len(), 1);
    assert_ne!(app.files.pending_lists[0].handle.id, second_id);
    finish(&mut app).await;
    assert!(app.files.has_listing(&root));
}

#[tokio::test]
async fn scm_file_discard_menu_tracks_path_across_refresh() {
    let (dir, mut app) = fixture();
    let root = dir.path();
    finish(&mut app).await;
    app.session.activity = ActivityTab::Git;
    git(root, &["add", "--", "outside.txt"]);
    std::fs::write(root.join("outside.txt"), "unstaged\n").unwrap();
    app.scm
        .set_status(Some(app.services.git.status(root).unwrap()));
    let index = app
        .scm
        .slices()
        .0
        .iter()
        .position(|e| e.path == "outside.txt")
        .unwrap();
    app.open_staging_context_menu(StagingColumn::Unstaged, index, 25, 4);
    // A background Git refresh removes an earlier row while the menu is open.
    git(root, &["restore", "--worktree", "--", "a.rs"]);
    app.scm
        .set_status(Some(app.services.git.status(root).unwrap()));
    let new_index = app
        .scm
        .slices()
        .0
        .iter()
        .position(|e| e.path == "outside.txt")
        .unwrap();
    assert_ne!(index, new_index);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|frame| {
            forge_ui::draw_context_menu(
                frame,
                &forge_theme::Theme::modern_ide(),
                app.session.context_menu.as_mut().unwrap(),
            );
        })
        .unwrap();
    let menu = app.session.context_menu.as_ref().unwrap();
    let item = menu
        .items
        .iter()
        .position(|i| i.action == ContextAction::DiscardChanges)
        .unwrap();
    let (column, row) = (
        menu.area.x + 2,
        menu.area.y + 1 + (item - menu.scroll) as u16,
    );
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    });
    match app.tools.panel.as_ref().map(|p| &p.kind) {
        Some(PanelKind::Confirm(Operation::Git(GitAction::Discard(paths)))) => {
            assert_eq!(paths, &["outside.txt"])
        }
        _ => panic!("expected discard confirmation"),
    }
    assert_eq!(
        std::fs::read_to_string(root.join("outside.txt")).unwrap(),
        "unstaged\n"
    );
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    finish(&mut app).await;
    assert_eq!(
        std::fs::read_to_string(root.join("outside.txt")).unwrap(),
        "changed\n"
    );
    assert_eq!(git(root, &["show", ":outside.txt"]), "changed\n");
    assert_eq!(
        std::fs::read_to_string(root.join("folder/nested/b.rs")).unwrap(),
        "changed\n"
    );
    assert!(!app.scm.slices().0.iter().any(|e| e.path == "outside.txt"));
}

#[tokio::test]
async fn scm_file_revert_menu_removes_untracked_after_confirmation() {
    let (dir, mut app) = fixture();
    let root = dir.path();
    finish(&mut app).await;
    app.session.activity = ActivityTab::Git;
    std::fs::write(root.join("new.txt"), "keep\n").unwrap();
    app.scm
        .set_status(Some(app.services.git.status(root).unwrap()));
    let index = app
        .scm
        .slices()
        .0
        .iter()
        .position(|e| e.path == "new.txt")
        .unwrap();
    app.open_staging_context_menu(StagingColumn::Unstaged, index, 25, 4);
    assert!(app
        .session
        .context_menu
        .as_ref()
        .unwrap()
        .items
        .iter()
        .any(|i| i.action == ContextAction::DiscardChanges && i.enabled));
    assert_eq!(
        std::fs::read_to_string(root.join("new.txt")).unwrap(),
        "keep\n"
    );
    app.apply_context_action(ContextAction::DiscardChanges);
    assert!(root.join("new.txt").exists());
    app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    finish(&mut app).await;
    assert!(!root.join("new.txt").exists());
}

#[tokio::test]
async fn revert_directory_affects_exact_unstaged_files_under_clicked_scope() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    let root = dir.path();
    git(root, &["add", "--", "folder/nested/b.rs"]);
    std::fs::write(root.join("folder/nested/b.rs"), "second worktree edit\n").unwrap();
    std::fs::write(root.join("folder/nested/keep-untracked.tmp"), "KEEP\n").unwrap();
    app.scm
        .set_status(Some(app.services.git.status(root).unwrap()));

    app.enter_git_sidebar();
    let idx = app
        .scm_rows()
        .iter()
        .position(|row| {
            matches!(row, ScmRow::Folder {
            column: StagingColumn::Unstaged, path, .. } if path == "folder")
        })
        .unwrap();
    app.scm.scm_selected = idx;
    app.discard_selection();
    let panel = app.tools.panel.as_ref().expect("requires confirmation");
    match &panel.kind {
        PanelKind::Confirm(Operation::Git(GitAction::RevertWorktree { tracked, untracked })) => {
            assert_eq!(tracked, &["folder/nested/b.rs"]);
            assert_eq!(untracked, &["folder/nested/keep-untracked.tmp"]);
        }
        _ => panic!("expected scoped discard confirmation"),
    }
    assert_eq!(
        std::fs::read_to_string(root.join("folder/nested/b.rs")).unwrap(),
        "second worktree edit\n"
    );
    app.handle_tools_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(
        std::fs::read_to_string(root.join("folder/nested/b.rs")).unwrap(),
        "second worktree edit\n"
    );

    // The right-click menu must ignore unrelated marked Git rows.
    app.tools
        .marks
        .toggle_git(root.join("outside.txt"), DiffSide::Unstaged);
    app.open_staging_folder_menu(idx, 4, 6);
    assert!(app
        .session
        .context_menu
        .as_ref()
        .unwrap()
        .items
        .iter()
        .any(|i| i.action == ContextAction::DiscardChanges));
    app.apply_context_action(ContextAction::DiscardChanges);
    match &app.tools.panel.as_ref().unwrap().kind {
        PanelKind::Confirm(Operation::Git(GitAction::RevertWorktree { tracked, untracked })) => {
            assert_eq!(tracked, &["folder/nested/b.rs"]);
            assert_eq!(untracked, &["folder/nested/keep-untracked.tmp"]);
        }
        _ => panic!("right-click must be scoped to folder, not marks"),
    }
    app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    finish(&mut app).await;
    assert_eq!(
        std::fs::read_to_string(root.join("folder/nested/b.rs")).unwrap(),
        "changed\n"
    );
    assert_eq!(git(root, &["show", ":folder/nested/b.rs"]), "changed\n");
    assert!(!root.join("folder/nested/keep-untracked.tmp").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("outside.txt")).unwrap(),
        "changed\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("a.rs")).unwrap(),
        "changed\n"
    );
}

#[tokio::test]
async fn files_directory_discard_context_targets_directory_not_marks() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    let root = dir.path();
    app.tools.marks.files.insert(root.join("outside.txt"));
    let folder_idx = app
        .files
        .visible
        .iter()
        .position(|r| r.entry.path == root.join("folder"))
        .unwrap();
    app.open_file_context_menu(folder_idx, 3, 5);
    assert!(app
        .session
        .context_menu
        .as_ref()
        .unwrap()
        .items
        .iter()
        .any(|i| i.action == ContextAction::DiscardChanges));
    app.apply_context_action(ContextAction::DiscardChanges);
    match &app.tools.panel.as_ref().unwrap().kind {
        PanelKind::Confirm(Operation::Git(GitAction::Discard(paths))) => {
            assert_eq!(paths, &["folder/nested/b.rs"]);
        }
        _ => panic!("file tree folder discard must be precisely scoped"),
    }
    assert!(app.tools.marks.files.contains(&root.join("outside.txt")));
    app.handle_tools_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
}

#[tokio::test]
async fn compact_git_folder_click_expands_entire_single_child_chain_once() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.enter_git_sidebar();
    let rows = app.scm_rows();
    let index = rows
        .iter()
        .position(|row| {
            matches!(row, ScmRow::Folder { column: StagingColumn::Unstaged,
            path, expanded: false, .. } if path == "folder")
        })
        .unwrap();
    // This is a mouse click, not a second click on an already selected row.
    app.layout_state.geometry.list = Rect::new(0, 2, 40, 20);
    app.layout_state.geometry.list_inner = Rect::new(0, 2, 40, 20);
    app.scm.scroll_scm = 0;
    app.scm.sticky_headers.clear();
    app.scm.scm_selected = 0;
    app.handle_mouse_content(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 4,
        row: 2 + index as u16,
        modifiers: KeyModifiers::NONE,
    });
    let rows = app.scm_rows();
    assert!(app.scm.expanded(StagingColumn::Unstaged).contains("folder"));
    assert!(app
        .scm
        .expanded(StagingColumn::Unstaged)
        .contains("folder/nested"));
    let compressed = rows
        .iter()
        .position(|row| {
            matches!(row, ScmRow::Folder { path, name, expanded: true, .. }
            if path == "folder/nested" && name == "folder / nested")
        })
        .unwrap();
    assert_eq!(app.scm.scm_selected, compressed);
    assert!(rows.iter().any(
        |row| app.scm.status().as_ref().is_some_and(|status| scm_entry(
            row,
            &status.unstaged,
            &status.staged
        )
        .is_some_and(|entry| entry.path == "folder/nested/b.rs"))
    ));
    // The next click collapses the one visible compact row, not another
    // hidden segment.
    app.toggle_scm_expand_at(compressed);
    assert!(!app
        .scm
        .expanded(StagingColumn::Unstaged)
        .contains("folder/nested"));
    assert!(!app.scm_rows().iter().any(|row| matches!(
        row,
        ScmRow::Change {
            column: StagingColumn::Unstaged,
            ..
        }
    ) && scm_entry(
        row,
        &app.scm.status().as_ref().unwrap().unstaged,
        &app.scm.status().as_ref().unwrap().staged
    )
    .is_some_and(|entry| entry.path == "folder/nested/b.rs")));
}

#[test]
fn implicit_compact_chain_stops_at_direct_files_or_sibling_folders() {
    let single = App::compact_expand_paths(
        "forge-config",
        ["forge-config/src/lib.rs", "forge-config/src/mod.rs"],
    );
    assert_eq!(single, ["forge-config", "forge-config/src"]);
    let branch = App::compact_expand_paths(
        "forge-config",
        ["forge-config/src/lib.rs", "forge-config/tests/a.rs"],
    );
    assert_eq!(branch, ["forge-config"]);
    let file = App::compact_expand_paths(
        "forge-config",
        ["forge-config/src/lib.rs", "forge-config/Cargo.toml"],
    );
    assert_eq!(file, ["forge-config"]);
}

#[tokio::test]
async fn compact_staged_folder_expands_to_file_in_one_action() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    git(dir.path(), &["add", "--", "folder/nested/b.rs"]);
    app.scm
        .set_status(Some(app.services.git.status(dir.path()).unwrap()));
    app.enter_git_sidebar();
    let first = app
        .scm_rows()
        .iter()
        .position(|row| {
            matches!(row, ScmRow::Folder {
            column: StagingColumn::Staged, path, expanded: false, ..
        } if path == "folder")
        })
        .unwrap();
    app.toggle_scm_expand_at(first);
    assert!(app
        .scm
        .expanded(StagingColumn::Staged)
        .contains("folder/nested"));
    assert!(app.scm_rows().iter().any(|row| {
        let (unstaged, staged) = app.scm_slices();
        scm_entry(row, unstaged, staged).is_some_and(|entry| {
            entry.path == "folder/nested/b.rs" && entry.side == DiffSide::Staged
        })
    }));
}

#[tokio::test]
async fn compact_folders_disabled_keeps_one_level_per_action() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.config.compact_folders = false;
    app.enter_git_sidebar();
    let first = app
        .scm_rows()
        .iter()
        .position(|row| {
            matches!(row, ScmRow::Folder {
            column: StagingColumn::Unstaged, path, expanded: false, ..
        } if path == "folder")
        })
        .unwrap();
    app.toggle_scm_expand_at(first);
    assert!(app.scm.expanded(StagingColumn::Unstaged).contains("folder"));
    assert!(!app
        .scm
        .expanded(StagingColumn::Unstaged)
        .contains("folder/nested"));
}

#[tokio::test]
async fn compact_files_folder_one_click_loads_uncached_chain_async() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("forge-config/src")).unwrap();
    std::fs::write(root.join("forge-config/src/lib.rs"), "hello\n").unwrap();
    let mut app = create_workspace_at(ColorMode::Ansi16, root.to_owned());
    finish(&mut app).await;
    let first = app
        .files
        .visible
        .iter()
        .position(|row| row.entry.path == root.join("forge-config"))
        .unwrap();
    assert!(!app.files.has_listing(&root.join("forge-config")));
    app.toggle_expand_at(first);
    finish(&mut app).await;
    assert!(app.files.expanded.contains(&root.join("forge-config")));
    assert!(app.files.expanded.contains(&root.join("forge-config/src")));
    assert!(!app.files.compact_expansion_pending());
    let rows = &app.files.visible;
    let merged = rows
        .iter()
        .position(|row| {
            row.entry.path == root.join("forge-config/src")
                && row.entry.name == "forge-config / src"
                && row.expanded
        })
        .unwrap();
    assert_eq!(app.files.selected, merged);
    assert!(rows
        .iter()
        .any(|row| row.entry.path == root.join("forge-config/src/lib.rs")));
    app.toggle_expand_at(merged);
    assert!(!app
        .files
        .visible
        .iter()
        .any(|row| row.entry.path == root.join("forge-config/src/lib.rs")));
}

#[tokio::test]
async fn git_double_click_opens_worktree_file_but_single_click_keeps_diff() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    app.enter_git_sidebar();
    let rows = app.scm_rows();
    let index = rows
        .iter()
        .position(|row| {
            scm_entry(
                row,
                &app.scm.status().as_ref().unwrap().unstaged,
                &app.scm.status().as_ref().unwrap().staged,
            )
            .is_some_and(|e| e.path == "a.rs")
        })
        .unwrap();
    app.layout_state.geometry.list = Rect::new(0, 2, 40, 20);
    app.layout_state.geometry.list_inner = Rect::new(0, 2, 40, 20);
    app.scm.scroll_scm = 0;
    app.scm.sticky_headers.clear();
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 5,
        row: 2 + index as u16,
        modifiers: KeyModifiers::NONE,
    };
    app.handle_mouse_content(click);
    assert_eq!(app.session.activity, ActivityTab::Git);
    assert_eq!(app.scm.scm_selected, index);
    app.handle_mouse_content(click);
    assert_eq!(app.session.activity, ActivityTab::Files);
    finish(&mut app).await;
    assert_eq!(
        app.files.visible[app.files.selected].entry.path,
        dir.path().join("a.rs")
    );
    assert_eq!(
        app.preview_state.preview.as_ref().unwrap().path,
        dir.path().join("a.rs")
    );
}

#[tokio::test]
async fn mouse_wheel_scrolls_files_without_changing_selection_or_preview() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    let root = dir.path();
    let src = root.join("src");
    app.files.visible = std::iter::once(TreeRow {
        entry: Entry {
            id: forge_model::PathId(101),
            name: "src".into(),
            path: src.clone(),
            kind: EntryKind::Directory,
        },
        depth: 0,
        expanded: true,
    })
    .chain((0..35).map(|n| TreeRow {
        entry: Entry {
            id: forge_model::PathId(102 + n),
            name: format!("f{n:02}.txt"),
            path: src.join(format!("f{n:02}.txt")),
            kind: EntryKind::File,
        },
        depth: 1,
        expanded: false,
    }))
    .collect();
    app.files.selected = 0;
    app.files.scroll = 0;
    app.session.focus = PaneFocus::List;
    app.layout_state.geometry.list = Rect::new(0, 2, 32, 9);
    app.layout_state.geometry.list_inner = Rect::new(0, 2, 32, 9);
    app.layout_state.geometry.preview = Rect::new(34, 2, 45, 9);
    let preview_before = app.preview_state.preview.as_ref().map(|p| p.path.clone());
    for _ in 0..4 {
        app.handle_mouse_content(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 5,
            row: 6,
            modifiers: KeyModifiers::NONE,
        });
    }
    assert_eq!(app.files.scroll, 12);
    assert_eq!(
        app.files.selected, 0,
        "wheel must not move the selected file"
    );
    assert_eq!(app.session.focus, PaneFocus::List);
    assert!(!app.files.follow_selection);
    assert_eq!(
        app.preview_state.preview.as_ref().map(|p| p.path.clone()),
        preview_before
    );

    // The sticky ancestor of the first visible row should be src.
    assert_eq!(
        forge_ui::find_parent_row(&app.files.visible, app.files.scroll),
        Some(0)
    );
    app.move_sel(1);
    assert!(
        app.files.follow_selection,
        "keyboard selection restores follow mode"
    );
    assert_eq!(app.files.selected, 1);
}

#[tokio::test]
async fn mouse_wheel_scrolls_git_tree_without_changing_selected_diff() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.enter_git_sidebar();
    assert!(app.scm_rows().len() > 4);
    app.layout_state.geometry.list = Rect::new(0, 2, 40, 8);
    app.layout_state.geometry.list_inner = Rect::new(0, 2, 40, 8);
    app.layout_state.geometry.preview = Rect::new(42, 2, 55, 8);
    let selected = app.scm.scm_selected;
    let pending = app.preview_state.pending_diff.as_ref().map(|p| p.handle.id);
    app.handle_mouse_content(MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: 4,
        row: 5,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.scm.scroll_scm, 3);
    assert_eq!(app.scm.scm_selected, selected);
    assert!(!app.scm.follow_selection);
    assert_eq!(
        app.preview_state.pending_diff.as_ref().map(|p| p.handle.id),
        pending
    );
    app.move_scm(1);
    assert!(app.scm.follow_selection);
}

#[tokio::test]
async fn tool_list_navigation_separates_selection_detail_and_mouse_scroll() {
    let (_dir, mut app) = fixture();
    let mut panel = Panel::new(PanelKind::Files, "Find file");
    panel.rows = (0..50)
        .map(|i| ToolRow {
            label: format!("file_{i:02}.rs"),
            value: RowValue::File(app.files.root().join(format!("file_{i:02}.rs")), 1),
        })
        .collect();
    panel.list_area = Rect::new(0, 3, 35, 8);
    panel.scroll_limit = 80;
    app.tools.panel = Some(panel);

    app.handle_tools_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
    assert_eq!(app.tools.panel.as_ref().unwrap().selected, 7);
    assert_eq!(app.tools.panel.as_ref().unwrap().scroll, 0);
    app.handle_tools_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
    assert_eq!(app.tools.panel.as_ref().unwrap().selected, 0);
    app.handle_tools_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::CONTROL));
    assert_eq!(app.tools.panel.as_ref().unwrap().scroll, 10);
    assert_eq!(app.tools.panel.as_ref().unwrap().selected, 0);

    let wheel = |column, row| MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    app.handle_tools_mouse(wheel(4, 4));
    assert_eq!(app.tools.panel.as_ref().unwrap().list_offset, 3);
    assert_eq!(app.tools.panel.as_ref().unwrap().selected, 0);
    assert_eq!(app.tools.panel.as_ref().unwrap().scroll, 10);

    app.handle_tools_mouse(wheel(45, 20));
    assert_eq!(app.tools.panel.as_ref().unwrap().list_offset, 3);
    assert_eq!(app.tools.panel.as_ref().unwrap().scroll, 13);

    app.handle_tools_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 4,
        row: 4,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.tools.panel.as_ref().unwrap().selected, 4);
    assert_eq!(app.tools.panel.as_ref().unwrap().scroll, 0);
}

#[tokio::test]
async fn tool_branch_default_and_doubleclick_share_safe_confirmation() {
    let (dir, mut app) = fixture();
    git(dir.path(), &["branch", "feature/safe"]);
    finish(&mut app).await;
    app.open_tools(PanelKind::Git(GitQuery::Branches));
    finish(&mut app).await;
    let panel = app.tools.panel.as_ref().unwrap();
    assert!(matches!(&panel.rows[panel.selected].value,
        RowValue::Git(item) if item.id == "main"));
    let branch_index = panel
        .rows
        .iter()
        .position(|row| matches!(&row.value, RowValue::Git(item) if item.id == "feature/safe"))
        .unwrap();
    let area = Rect::new(0, 3, 38, 12);
    app.tools.panel.as_mut().unwrap().list_area = area;
    app.tools.panel.as_mut().unwrap().list_offset = 0; // as a full-size render would clamp
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 3,
        row: area.y + branch_index as u16,
        modifiers: KeyModifiers::NONE,
    };
    app.handle_tools_mouse(click);
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Git(GitQuery::Branches))
    ));
    app.handle_tools_mouse(click);
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Confirm(_))
    ));
    assert_eq!(
        git(dir.path(), &["branch", "--show-current"]).trim(),
        "main"
    );
    app.handle_tools_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Git(GitQuery::Branches))
    ));
}

#[tokio::test]
async fn reopening_filename_search_starts_fresh_and_old_hits_cannot_be_activated() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.open_tools(PanelKind::Files);
    finish(&mut app).await;
    app.tools.panel.as_mut().unwrap().input = tui_input::Input::new("a.rs".into());
    app.reload_tools();
    finish(&mut app).await;
    app.close_tools();
    app.open_tools(PanelKind::Files);
    assert_eq!(app.tools.panel.as_ref().unwrap().input.value(), "");

    finish(&mut app).await;
    assert!(!app.tools.panel.as_ref().unwrap().rows.is_empty());
    app.tools.panel.as_mut().unwrap().input = tui_input::Input::new("missing-name".into());
    app.reload_tools();
    assert!(app.tools.panel.as_ref().unwrap().rows.is_empty());
    app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(
        matches!(
            app.tools.panel.as_ref().map(|p| &p.kind),
            Some(PanelKind::Files)
        ),
        "Enter must not open a previous query's file while the new query loads"
    );
}

#[tokio::test]
async fn search_drafts_remain_per_worktree_and_parent_command_back_is_stable() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    app.open_tools(PanelKind::Content);
    let panel = app.tools.panel.as_mut().unwrap();
    panel.input = tui_input::Input::new("needle".into());
    panel.regex = true;
    app.close_tools();
    app.open_tools(PanelKind::Content);
    let panel = app.tools.panel.as_ref().unwrap();
    assert_eq!(panel.input.value(), "needle");
    assert!(panel.regex);

    // Switching to Commands and back retains the whole search session.
    app.open_history_child(PanelKind::Commands);
    app.handle_tools_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    let panel = app.tools.panel.as_ref().unwrap();
    assert!(matches!(panel.kind, PanelKind::Content));
    assert_eq!(panel.input.value(), "needle");
    app.close_tools();

    let other = tempfile::tempdir().unwrap();
    app.switch_workspace(other.path().to_path_buf());
    app.open_tools(PanelKind::Content);
    assert_eq!(app.tools.panel.as_ref().unwrap().input.value(), "");
    assert!(!app.tools.panel.as_ref().unwrap().regex);
    app.close_tools();
    app.switch_workspace(dir.path().to_path_buf());
    app.open_tools(PanelKind::Content);
    assert_eq!(app.tools.panel.as_ref().unwrap().input.value(), "needle");
    assert!(app.tools.panel.as_ref().unwrap().regex);
}

#[tokio::test]
async fn no_git_repository_command_palette_filters_git_actions() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_path_buf());
    app.open_tools(PanelKind::Commands);
    app.tools.panel.as_mut().unwrap().input = tui_input::Input::new("Push".into());
    app.reload_tools();
    let panel = app.tools.panel.as_ref().unwrap();
    assert!(panel.rows.is_empty());
    assert!(panel.message.contains("Git operations need a repository"));
}

#[tokio::test]
async fn scm_section_right_click_has_group_actions_with_safe_discard() {
    let (dir, mut app) = fixture();
    let root = dir.path();
    app.session.activity = ActivityTab::Git;
    let section = app
        .scm_rows()
        .iter()
        .position(|row| {
            matches!(
                row,
                ScmRow::Section {
                    column: StagingColumn::Unstaged,
                    ..
                }
            )
        })
        .unwrap();
    app.open_staging_section_menu(section, 3, 4);
    let menu = app.session.context_menu.as_ref().unwrap();
    assert_eq!(
        menu.target,
        ContextTarget::StagingSection {
            column: StagingColumn::Unstaged
        }
    );
    assert_eq!(
        menu.items
            .iter()
            .map(|item| item.action)
            .collect::<Vec<_>>(),
        vec![
            ContextAction::DiscardAllChanges,
            ContextAction::StageAllChanges,
            ContextAction::StashUnstagedChanges,
            ContextAction::StashAllChanges,
        ]
    );
    assert!(menu.items.iter().all(|item| item.enabled));

    std::fs::write(root.join("new-untracked"), "preserve me\n").unwrap();
    app.apply_context_action(ContextAction::DiscardAllChanges);
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Confirm(Operation::Git(GitAction::Discard(_))))
    ));
    assert!(root.join("new-untracked").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("a.rs")).unwrap(),
        "changed\n"
    );
}

#[tokio::test]
async fn scm_section_stage_all_then_unstage_all_preserves_worktree() {
    let (dir, mut app) = fixture();
    let root = dir.path();
    app.session.activity = ActivityTab::Git;
    std::fs::write(root.join("untracked-file"), "new\n").unwrap();
    app.scm
        .set_status(Some(app.services.git.status(root).unwrap()));
    let section = app
        .scm_rows()
        .iter()
        .position(|row| {
            matches!(
                row,
                ScmRow::Section {
                    column: StagingColumn::Unstaged,
                    ..
                }
            )
        })
        .unwrap();
    app.open_staging_section_menu(section, 3, 4);
    app.apply_context_action(ContextAction::StageAllChanges);
    assert!(app.scm.pending_write.is_some());
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if app.poll_pending_write() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(!git(root, &["diff", "--cached", "--name-only"]).is_empty());
    assert!(git(root, &["status", "--porcelain"])
        .lines()
        .all(|line| !line.starts_with("??")));

    app.scm
        .set_status(Some(app.services.git.status(root).unwrap()));
    let staged = app
        .scm_rows()
        .iter()
        .position(|row| {
            matches!(
                row,
                ScmRow::Section {
                    column: StagingColumn::Staged,
                    ..
                }
            )
        })
        .unwrap();
    app.open_staging_section_menu(staged, 3, 4);
    assert_eq!(
        app.session.context_menu.as_ref().unwrap().items[0].action,
        ContextAction::UnstageAllChanges
    );
    app.apply_context_action(ContextAction::UnstageAllChanges);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if app.poll_pending_write() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(git(root, &["diff", "--cached", "--name-only"]).is_empty());
    assert!(root.join("untracked-file").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("a.rs")).unwrap(),
        "changed\n"
    );
}

#[tokio::test]
async fn scm_section_right_click_and_keyboard_open_same_menu() {
    let (_dir, mut app) = fixture();
    app.session.activity = ActivityTab::Git;
    app.layout_state.geometry.list = Rect::new(0, 0, 45, 25);
    app.layout_state.geometry.list_inner = Rect::new(0, 0, 45, 25);
    app.scm.scroll_scm = 0;
    app.handle_mouse_content(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: 2,
        row: 0,
        modifiers: KeyModifiers::NONE,
    });
    assert!(matches!(
        app.session.context_menu.as_ref().map(|menu| &menu.target),
        Some(ContextTarget::StagingSection {
            column: StagingColumn::Unstaged
        })
    ));
    app.dismiss_menu();
    app.scm.scm_selected = 0;
    app.session.focus = PaneFocus::List;
    app.handle_key(KeyEvent::new(KeyCode::F(10), KeyModifiers::SHIFT));
    assert!(matches!(
        app.session.context_menu.as_ref().map(|menu| &menu.target),
        Some(ContextTarget::StagingSection {
            column: StagingColumn::Unstaged
        })
    ));
}

#[tokio::test]
async fn workspace_switcher_opens_non_git_directory_and_restores_recent_roots() {
    let (dir, mut app) = fixture();
    finish(&mut app).await;
    let original = dir.path().to_path_buf();
    let plain = tempfile::tempdir().unwrap();
    std::fs::write(plain.path().join("standalone.txt"), "standalone").unwrap();
    let plain_root = plain.path().canonicalize().unwrap();

    app.open_tools(PanelKind::Workspaces);
    assert!(app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .any(|row| matches!(&row.value, RowValue::Workspace(path) if path == &original)));

    app.handle_tools_key(KeyEvent::new(KeyCode::Char('O'), KeyModifiers::NONE));
    assert!(matches!(
        app.tools.panel.as_ref().unwrap().kind,
        PanelKind::PathPicker(_)
    ));
    app.handle_tools_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL));
    assert!(matches!(
        app.tools.panel.as_ref().unwrap().kind,
        PanelKind::Prompt(PromptAction::OpenWorkspace)
    ));
    app.tools.panel.as_mut().unwrap().input =
        tui_input::Input::new(plain_root.to_string_lossy().to_string());
    app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    finish(&mut app).await;
    assert_eq!(app.files.root(), plain_root);
    assert!(
        app.scm.status().is_none(),
        "plain workspace must not inherit Git"
    );
    assert!(app
        .files
        .visible
        .iter()
        .any(|row| row.entry.name == "standalone.txt"));

    app.open_tools(PanelKind::Workspaces);
    let recent = app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .find(|row| matches!(&row.value, RowValue::Workspace(path) if path == &original))
        .unwrap()
        .value
        .clone();
    app.activate_tool_row(PanelKind::Workspaces, recent);
    finish(&mut app).await;
    assert_eq!(app.files.root(), original);
    assert!(app.scm.status().is_some());
    assert_eq!(app.config.recent_workspaces.first(), Some(&original));
    assert_eq!(app.config.recent_workspaces.get(1), Some(&plain_root));
}

#[tokio::test]
async fn session_picker_filters_and_jumps_across_workspaces() {
    let (dir, mut app) = fixture();
    app.workspace_storage = None;
    let original = dir.path().canonicalize().unwrap();
    let other = tempfile::tempdir().unwrap();
    let other_root = other.path().canonicalize().unwrap();
    app.open_terminal_tab();
    let first = app.terminals.active.as_ref().unwrap().id;
    app.terminals.get_mut(first).unwrap().name = "unique-first-session".into();
    assert!(app.rename_agent_session(first, "My runtime task"));
    app.switch_workspace(other_root.clone());
    app.open_terminal_tab();
    let second = app.terminals.active.as_ref().unwrap().id;
    assert_ne!(first, second);

    app.open_tools(PanelKind::Sessions);
    assert_eq!(app.tools.panel.as_ref().unwrap().rows.len(), 2);
    app.tools.panel.as_mut().unwrap().input = tui_input::Input::new("unique-first-session".into());
    app.reload_tools();
    let rows = &app.tools.panel.as_ref().unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert!(matches!(rows[0].value, RowValue::Session(id) if id == first));
    app.tools.panel.as_mut().unwrap().input = tui_input::Input::new("my runtime task".into());
    app.reload_tools();
    let rows = &app.tools.panel.as_ref().unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert!(rows[0].label.contains("My runtime task"));
    assert!(matches!(rows[0].value, RowValue::Session(id) if id == first));
    app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.files.root(), original);
    assert!(app.agent_desktop());
    assert_eq!(app.terminals.active.as_ref().unwrap().id, first);
    assert!(app.terminals.get(second).is_some());
}

#[tokio::test]
async fn workspace_picker_browses_filters_and_opens_without_typing_paths() {
    let (dir, mut app) = fixture();
    let original = dir.path().to_path_buf();
    std::fs::create_dir(original.join(".hidden-test")).unwrap();
    app.open_tools(PanelKind::Workspaces);
    app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    finish(&mut app).await;
    assert!(matches!(
        app.tools.panel.as_ref().unwrap().kind,
        PanelKind::PathPicker(_)
    ));
    assert!(app.tools.panel.as_ref().unwrap().rows.iter().any(
        |row| matches!(&row.value, RowValue::BrowsePath(path) if path == &original.join("folder"))
    ));
    assert!(!app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .any(|row| row.label.contains(".hidden-test")));
    app.handle_tools_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::CONTROL));
    assert!(app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .any(|row| row.label.contains(".hidden-test")));
    assert!(
        app.tools.pending_picker.is_none(),
        "hidden toggle uses cached entries"
    );
    for ch in "fold".chars() {
        app.handle_tools_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
    }
    assert!(
        app.tools.pending_picker.is_none(),
        "filter must not start another directory scan"
    );
    assert_eq!(app.tools.panel.as_ref().unwrap().rows.len(), 1);
    app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    finish(&mut app).await;
    assert!(
        matches!(&app.tools.panel.as_ref().unwrap().kind, PanelKind::PathPicker(picker) if picker.directory() == original.join("folder"))
    );
    assert_eq!(
        app.files.root(),
        original,
        "browsing must not switch workspace"
    );
    app.handle_tools_key(KeyEvent::new(KeyCode::Up, KeyModifiers::ALT));
    // Open a path prompt while the directory load is pending, then cancel.
    app.handle_tools_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL));
    app.handle_tools_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    finish(&mut app).await;
    assert!(app.tools.panel.as_ref().unwrap().rows.iter().any(
        |row| matches!(&row.value, RowValue::BrowsePath(path) if path == &original.join("folder"))
    ));
    app.handle_tools_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(
        app.tools.panel.as_ref().unwrap().kind,
        PanelKind::Workspaces
    ));
    app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    app.navigate_path_picker(original.join("folder/nested"));
    finish(&mut app).await;
    app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL));
    finish(&mut app).await;
    assert_eq!(
        app.files.root(),
        original.join("folder/nested").canonicalize().unwrap()
    );
    assert!(app.tools.panel.is_none());
}

#[tokio::test]
async fn workspace_prompt_rejects_missing_directory_without_switching() {
    let (dir, mut app) = fixture();
    let original = dir.path().to_path_buf();
    app.open_tools(PanelKind::Workspaces);
    app.handle_tools_key(KeyEvent::new(KeyCode::Char('O'), KeyModifiers::NONE));
    app.handle_tools_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL));
    app.tools.panel.as_mut().unwrap().input =
        tui_input::Input::new(original.join("not-a-directory").to_string_lossy().into());
    app.handle_tools_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.files.root(), original);
    assert!(matches!(
        app.tools.panel.as_ref().unwrap().kind,
        PanelKind::Prompt(PromptAction::OpenWorkspace)
    ));
    assert!(app
        .tools
        .panel
        .as_ref()
        .unwrap()
        .message
        .contains("Cannot open directory"));
}

#[cfg(unix)]
#[tokio::test]
async fn embedded_terminal_tabs_keep_sessions_and_close_independently() {
    let (_dir, mut app) = fixture();
    app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
    assert!(app.terminals.active.as_ref().unwrap().is_visible());
    let first_revision = app.terminals.active.as_ref().unwrap().revision.clone();
    let first_id = app.terminals.active.as_ref().unwrap().id;
    let shift_ctrl = KeyModifiers::CONTROL | KeyModifiers::SHIFT;
    app.handle_key(KeyEvent::new(KeyCode::Char('N'), shift_ctrl));
    assert_eq!(app.terminals.inactive().len(), 1);
    assert!(!app.terminals.inactive()[0].is_visible());
    assert!(!app.terminals.inactive()[0].is_focused());
    assert!(app.terminals.active.as_ref().unwrap().is_focused());
    assert_ne!(first_id, app.terminals.active.as_ref().unwrap().id);
    assert!(!std::sync::Arc::ptr_eq(
        &first_revision,
        &app.terminals.active.as_ref().unwrap().revision
    ));
    app.handle_key(KeyEvent::new(KeyCode::Left, shift_ctrl));
    assert!(!app.terminals.inactive()[0].is_visible());
    assert!(!app.terminals.inactive()[0].is_focused());
    assert!(app.terminals.active.as_ref().unwrap().is_focused());
    assert!(std::sync::Arc::ptr_eq(
        &first_revision,
        &app.terminals.active.as_ref().unwrap().revision
    ));
    app.handle_key(KeyEvent::new(KeyCode::Right, shift_ctrl));
    assert!(!std::sync::Arc::ptr_eq(
        &first_revision,
        &app.terminals.active.as_ref().unwrap().revision
    ));
    app.config.confirm_session_close = false;
    app.handle_key(KeyEvent::new(KeyCode::Char('W'), shift_ctrl));
    assert_eq!(app.terminals.inactive().len(), 0);
    assert!(std::sync::Arc::ptr_eq(
        &first_revision,
        &app.terminals.active.as_ref().unwrap().revision
    ));
    app.handle_key(KeyEvent::new(KeyCode::Char('W'), shift_ctrl));
    assert!(app.terminals.active.is_none());
}

#[tokio::test]
async fn files_p0_keyboard_clipboard_and_conflict() {
    let (dir, mut app) = fixture();
    let root = dir.path();
    finish(&mut app).await;
    app.session.focus = PaneFocus::List;
    let a = app
        .files
        .visible
        .iter()
        .position(|r| r.entry.path == root.join("a.rs"))
        .unwrap();
    let folder = app
        .files
        .visible
        .iter()
        .position(|r| r.entry.path == root.join("folder"))
        .unwrap();
    app.files.selected = a;
    app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(app.file_paste_available());
    app.files.selected = folder;
    app.handle_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL));
    finish(&mut app).await;
    assert_eq!(
        std::fs::read(root.join("a.rs")).unwrap(),
        std::fs::read(root.join("folder/a.rs")).unwrap()
    );
    app.close_tools();
    app.files.selected = app
        .files
        .visible
        .iter()
        .position(|r| r.entry.path == root.join("folder"))
        .unwrap();
    app.handle_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL));
    let Some(PanelKind::Prompt(action @ PromptAction::PasteConflict { .. })) =
        app.tools.panel.as_ref().map(|p| p.kind.clone())
    else {
        panic!("missing conflict prompt");
    };
    app.submit_prompt(action, "keep".into());
    finish(&mut app).await;
    assert!(root.join("folder/a (1).rs").exists());
    app.close_tools();
    app.files.selected = app
        .files
        .visible
        .iter()
        .position(|r| r.entry.path == root.join("a.rs"))
        .unwrap();
    app.handle_key(KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE));
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Confirm(Operation::Files(FileOperation::Trash(
            _
        ))))
    ));
    app.close_tools();
    app.handle_key(KeyEvent::new(KeyCode::Delete, KeyModifiers::SHIFT));
    assert!(matches!(
        app.tools.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Confirm(Operation::Files(FileOperation::Delete(
            _
        ))))
    ));
}

#[tokio::test]
async fn files_p0_shift_range_and_preview_copy_is_not_file_copy() {
    let (_dir, mut app) = fixture();
    finish(&mut app).await;
    app.session.focus = PaneFocus::List;
    app.files.selected = 0;
    app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
    assert_eq!(app.tools.marks.files.len(), 2);
    app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
    assert_eq!(app.tools.marks.files.len(), 1);
    app.session.focus = PaneFocus::Preview;
    app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(!app.file_paste_available());
}
