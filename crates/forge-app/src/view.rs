//! Kit components. Workspace state is scoped to this tree; only the palette is
//! process-wide. Draft text lives exclusively in the mounted commit editor.
use super::*;
use crate::splitter::{Axis as SplitterAxis, Splitter};
use crossterm::event::{Event, KeyEventKind};
use forge_ui::{
    draw_file_list, draw_scm_sidebar_indexed, FileListState, HorizontalScrollbar, PreviewView,
    StagingState,
};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
    Frame,
};
use ratatui_kit::{Component, ComponentDrawer, ComponentUpdater, Context};
use tui_input::backend::crossterm::EventHandler;
mod activity_bar;
mod agent_sidebar;
pub(crate) mod commit_detail;
pub(crate) mod dialog;
mod group_chat;
pub(super) mod image_preview;
mod terminal_tabs;
#[cfg(test)]
use agent_sidebar::agent_hover_surface;
use agent_sidebar::draw_agent_sidebar;

// Keep the terminal's own foreground and background. Accent belongs to small
// focus marks; selection is a quiet neutral surface, like NSH's TUI controls.
pub(crate) fn workspace_palette() -> Palette {
    let mut palette = Palette::default();
    // Never inherit the terminal profile background. Ubuntu's default purple
    // otherwise leaks through empty header/footer/sidebar cells, while code
    // panes paint their own dark background.
    palette.bg = Color::Rgb(18, 22, 25);
    palette.surface = Color::Rgb(41, 50, 54);
    palette.fg = Color::Rgb(218, 228, 223);
    palette.fg_dim = Color::Rgb(145, 161, 155);
    palette.accent = Color::Rgb(134, 203, 164);
    palette.border = Color::Rgb(53, 65, 65);
    palette.border_active = palette.accent;
    palette.selection = Color::Rgb(49, 69, 60);
    palette.on_accent = Color::Rgb(208, 235, 218);
    palette.success = Color::Rgb(134, 203, 164);
    palette.warning = Color::Rgb(211, 183, 128);
    palette.error = Color::Rgb(226, 130, 130);
    palette.info = Color::Rgb(128, 174, 202);
    palette
}

/// The history title is not part of either scrollable viewport. A one-row
/// divider uses the same pointer-capturing component as other workspace panes.
fn git_sidebar_regions(
    area: Rect,
    has_history: bool,
    expanded: bool,
    changes_percent: u16,
) -> (Rect, Rect, Rect, Rect) {
    if !has_history || area.height == 0 || area.width == 0 {
        return (area, Rect::default(), Rect::default(), Rect::default());
    }
    let divider = expanded && area.height >= 6;
    let available = area.height.saturating_sub(1 + u16::from(divider));
    let top_height = if divider {
        ((u32::from(available) * u32::from(changes_percent) / 100) as u16).clamp(2, available - 2)
    } else if expanded {
        // Even a very small terminal keeps the history title visible.
        available / 2
    } else {
        available
    };
    let top = Rect::new(area.x, area.y, area.width, top_height);
    let separator = if divider {
        Rect::new(area.x, top.bottom(), area.width, 1)
    } else {
        Rect::default()
    };
    let header = Rect::new(area.x, top.bottom() + u16::from(divider), area.width, 1);
    let bottom = Rect::new(
        area.x,
        header.bottom(),
        area.width,
        area.bottom().saturating_sub(header.bottom()),
    );
    (top, separator, header, bottom)
}

fn scrollbar_thumb(model: &App, palette: Palette, area: Rect, target: ScrollbarTarget) -> Color {
    let captured = model
        .scrollbar_drag
        .is_some_and(|(active, _)| active == target);
    let hovered = model
        .scrollbar_pointer
        .is_some_and(|point| area.contains(point));
    if captured || (hovered && !model.modal_open()) {
        palette.fg
    } else {
        palette.fg_dim
    }
}

/// Theme presets reuse the existing Ratatui Kit palette and persist via Config.theme.
/// Keep the original palette as the backwards-compatible default.
fn theme_palette(name: Option<&str>) -> Palette {
    let mut p = workspace_palette();
    let (bg, surface, fg, dim, accent, border, selection) = match name.unwrap_or("current") {
        "vscode-dark" => (
            0x1e1e1e, 0x252526, 0xd4d4d4, 0x858585, 0x569cd6, 0x3c3c3c, 0x264f78,
        ),
        "vscode-black" => (
            0x080808, 0x151515, 0xd4d4d4, 0x858585, 0x569cd6, 0x333333, 0x223852,
        ),
        "github-dark" => (
            0x0d1117, 0x161b22, 0xe6edf3, 0x8b949e, 0x58a6ff, 0x30363d, 0x264f78,
        ),
        "nord" => (
            0x2e3440, 0x3b4252, 0xeceff4, 0x9aa6b2, 0x88c0d0, 0x4c566a, 0x434c5e,
        ),
        _ => return p,
    };
    let color = |hex: u32| Color::Rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8);
    p.bg = color(bg);
    p.surface = color(surface);
    p.fg = color(fg);
    p.fg_dim = color(dim);
    p.accent = color(accent);
    p.border = color(border);
    p.border_active = color(accent);
    p.selection = color(selection);
    p.on_accent = color(fg);
    p.success = color(0x4ec9b0);
    p.warning = color(0xdcdcaa);
    p.error = color(0xf48771);
    p.info = color(accent);
    // Surface is used by the sidebar/header; the source preview retains `bg`.
    p
}

#[derive(Default, Props)]
pub struct WorkspaceProps {
    pub(super) reports: Option<ReportReader>,
    pub color_mode: ColorMode,
    pub(super) initial: Option<App>,
    pub(super) keyboard_enhancement: Option<std::sync::Arc<super::KeyboardEnhancement>>,
    pub(super) editor_handoff:
        Option<std::sync::Arc<std::sync::Mutex<Option<tools::EditorResume>>>>,
}

fn dispatch_outer_event(model: &mut App, event: Event) -> bool {
    if let Event::ClipboardResponse(body) = &event {
        use crate::outer_clipboard::{Action, Owner};
        if !crate::outer_clipboard_transport::current().available() {
            model.outer_clipboard.cancel();
            return true;
        }
        let owner = match model.typing_owner() {
            input_router::KeyOwner::Terminal => model
                .terminals
                .active
                .as_ref()
                .map(|t| Owner::Terminal(t.id)),
            input_router::KeyOwner::GroupChat => model.group_chat_draft_id().map(Owner::Group),
            _ => None,
        };
        let target = model
            .terminals
            .active
            .as_ref()
            .filter(|t| matches!(owner, Some(Owner::Terminal(id)) if id == t.id));
        match model.outer_clipboard.receive_bound(owner, body, || {
            target.and_then(|t| t.capture_image_target())
        }) {
            Action::None => {}
            Action::Query(query) => {
                use std::io::Write;
                let mut out = std::io::stdout().lock();
                if crate::outer_clipboard_transport::current()
                    .write_query(&mut out, query.as_bytes())
                    .and_then(|_| out.flush())
                    .is_err()
                {
                    model.outer_clipboard.cancel();
                }
            }
            Action::Paste {
                owner,
                mime,
                data,
                image_target,
            } => match owner {
                Owner::Group(draft) => model.group_chat_paste_image(draft, mime, data),
                Owner::Terminal(owner) => {
                    if let Some(term) = model
                        .terminals
                        .active
                        .as_mut()
                        .filter(|t| t.id == owner && t.is_focused())
                    {
                        let result = if mime == "text/plain" {
                            String::from_utf8(data)
                                .map_err(std::io::Error::other)
                                .and_then(|s| term.paste(&s))
                        } else {
                            term.paste_external_image(mime, data, image_target)
                        };
                        if let Err(error) = result {
                            model.session.status = format!("Clipboard paste failed: {error}");
                        }
                    }
                }
            },
        }
        return true;
    }
    if matches!(
        event,
        Event::Key(_) | Event::Mouse(_) | Event::Paste(_) | Event::FocusLost
    ) {
        model.outer_clipboard.cancel();
    }
    let nav_before = input_trace::nav_state(model);
    let input_event = event.clone();
    match event {
        Event::Key(key) if key.kind == KeyEventKind::Press => model.handle_key(key),
        Event::Mouse(mouse) => model.handle_mouse(mouse),
        Event::Paste(text) if model.handle_paste(&text) => {}
        _ => return false,
    }
    input_trace::event(&input_event, nav_before, input_trace::nav_state(model));
    true
}

impl App {
    /// Invalidate the previous surface once, before any pane registers controls.
    /// Preserve pointer positions for hover and leave semantic state untouched.
    pub(super) fn reset_rendered_hits(&mut self, window: Rect) {
        self.layout_state.geometry = PaneLayout {
            window,
            ..Default::default()
        };
        self.session.toasts.clear_hits();
        self.activity_hits.clear();
        self.commit_file_links.clear();
        self.workspace_tab_hits.clear();
        self.desktop_hits.clear();
        self.menu_hits.clear();
        self.agent_hits.clear();
        self.desktop.agent_list_area = Rect::default();
        self.terminal_tab_hits.clear();
        self.terminal_tab_bar = Rect::default();
        self.tab_interaction.clear_rendered();
    }
}

#[component]
pub fn Workspace(props: &mut WorkspaceProps, mut hooks: Hooks) -> impl Into<AnyElement<'static>> {
    // Route Ctrl-C through App so an editor copy cannot bypass dirty-close handling.
    hooks
        .use_context_mut::<ratatui_kit::SystemContext>()
        .set_auto_quit_on_ctrl_c(false);
    let app = hooks.use_state(|| {
        props
            .initial
            .take()
            .unwrap_or_else(|| create_workspace(props.color_mode))
    });
    let palette = theme_palette(app.read().config.theme.as_deref());
    let completed = app.read().services.jobs.completion_notifier();
    hooks.use_future(async move {
        loop {
            completed.notified().await;
            let mut model = app.write();
            model.poll_pending_list();
            model.poll_pending_status();
            model.poll_pending_preview();
            model.poll_pending_page();
            model.poll_file_find();
            model.poll_pending_diff();
            model.poll_pending_write();
            model.poll_tools();
            model.poll_editor();
            model.flush_workspace_changes();
            model.try_reveal();
            model.poll_history();
            model.poll_blame();
            model.tick_blame();
            model.poll_inline_diff();
            model.tick_inline_diff();
        }
    });
    // Expire short success/error notifications without repainting an idle
    // terminal on every tick. The separate write-status channel is a toast,
    // while sync state, branch and selected-file context remain persistent.
    let notice_app = app;
    hooks.use_future(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if notice_app.read().outer_clipboard.expired() {
                notice_app.write().outer_clipboard.cancel();
            }
            if notice_app.read().write_notice_needs_tick() {
                notice_app.write().expire_write_notice();
            }
            if notice_app
                .read()
                .session
                .toasts
                .needs_expire(Instant::now())
            {
                notice_app.write().session.toasts.expire(Instant::now());
            }
            if notice_app.read().terminal_copy_notice_expired() {
                notice_app.write().expire_terminal_copy_notice();
            }
        }
    });
    // Share one event-driven edge timer between terminal, preview and editor.
    // It sleeps completely when no selection can scroll.
    let selection_app = app;
    let selection_notify = selection_app.read().selection_scroll_notify.clone();
    hooks.use_future(async move {
        loop {
            selection_notify.notified().await;
            while selection_app.read().selection_autoscroll_active() {
                tokio::time::sleep(Duration::from_millis(50)).await;
                if selection_app.read().selection_autoscroll_active() {
                    selection_app.write().tick_selection_autoscroll();
                }
            }
        }
    });
    // Report visibility is independent of PTY readiness and host wake support.
    let reports = props.reports;
    let report_app = app;
    hooks.use_future(async move {
        let Some(read) = reports else { return };
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let root = {
                let model = report_app.read();
                if !model.agent_desktop() || model.agent_session_ids().is_empty() {
                    continue;
                }
                model.files.root().to_path_buf()
            };
            let path = root.clone();
            let Ok(Ok(snapshot)) = tokio::task::spawn_blocking(move || read(&path)).await else {
                continue;
            };
            let changed = {
                let model = report_app.read();
                model.agent_desktop()
                    && model.files.root() == root
                    && model.desktop.reports != snapshot
            };
            if changed {
                report_app.write().desktop.reports = snapshot;
            }
        }
    });
    // One background registry subscription. A detached thread avoids blocking
    // Tokio shutdown while the server is waiting for a membership change.
    #[cfg(unix)]
    {
        let created_app = app;
        hooks.use_future(async move {
            use forge_runtime::launcher::Endpoint;
            let Some(home) = forge_config::user_directory() else {
                return;
            };
            let Ok(endpoint) = Endpoint::new(&home) else {
                return;
            };
            let (tx, mut rx) = tokio::sync::mpsc::channel(1);
            std::thread::spawn(move || {
                let mut after = None;
                let mut offline_reported = false;
                let mut last_absent = false;
                while !tx.is_closed() {
                    let result = (|| -> anyhow::Result<Option<Vec<forge_runtime::SessionInfo>>> {
                        let Some(mut client) = endpoint.connect_existing()? else {
                            return Ok(Some(Vec::new()));
                        };
                        while !tx.is_closed() {
                            let snapshot = client.registry(after.clone(), 20_000)?;
                            if after.as_ref() != Some(&snapshot.cursor) {
                                after = Some(snapshot.cursor);
                                offline_reported = false;
                                if tx.blocking_send(Some(snapshot.sessions)).is_err() {
                                    break;
                                }
                            }
                        }
                        Ok(None)
                    })();
                    if tx.is_closed() {
                        break;
                    }
                    after = None;
                    let update = result.unwrap_or_default();
                    // send once per offline state (absent vs unreachable)
                    let absent = update.is_some();
                    if !offline_reported || last_absent != absent {
                        offline_reported = true;
                        last_absent = absent;
                        if tx.blocking_send(update).is_err() {
                            break;
                        }
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
            });
            while let Some(sessions) = rx.recv().await {
                let mut app = created_app.write();
                match sessions {
                    Some(sessions) => {
                        // Names changed by the CLI must reach open tabs before
                        // the next sidebar draw or save.
                        if app.terminals.sync_runtime_names(&sessions) {
                            app.save_workspace_state();
                        }
                        if app.agent_desktop() {
                            app.sync_created_runtime_snapshot(sessions)
                        } else {
                            app.terminals.set_runtime_listing(Some(&sessions))
                        }
                    }
                    None => app.terminals.set_runtime_listing(None),
                }
            }
        });
    }
    // Group chat can receive a new log entry even if every native PTY is
    // quiet. Check the selected log's metadata only while this view is open;
    // the existing PTY output path remains event-driven independently.
    let chat_app = app;
    hooks.use_future(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(350)).await;
            let (group_changed, chat_changed) = {
                let model = chat_app.read();
                (model.shared_groups_changed(), model.group_chat_changed())
            };
            if group_changed || chat_changed {
                let mut model = chat_app.write();
                if group_changed {
                    model.refresh_shared_groups();
                }
                model.group_chat_update();
            }
        }
    });
    // A PTY output event schedules the first frame immediately. Coalesce
    // subsequent output to 30 FPS, with no idle timer or hidden-panel redraw.
    let terminal_app = app;
    let terminal_notify = terminal_app.read().terminal_notify.clone();
    hooks.use_future(async move {
        loop {
            terminal_notify.notified().await;
            let profiles_ready = terminal_app
                .read()
                .shell_discovery
                .as_ref()
                .is_some_and(|r| r.lock().is_ok_and(|slot| slot.is_some()));
            if profiles_ready {
                terminal_app.write().poll_shell_discovery();
            }
            if terminal_app.read().group_launch_is_ready() {
                terminal_app.write().poll_group_launch();
            }
            let clipboard_read_ids: Vec<_> = {
                let model = terminal_app.read();
                model
                    .terminals
                    .inactive()
                    .iter()
                    .chain(model.terminals.active.iter())
                    .filter(|t| t.clipboard_reads_pending())
                    .map(|t| t.id)
                    .collect()
            };
            if !clipboard_read_ids.is_empty() {
                let mut model = terminal_app.write();
                let allowed = model.typing_owner() == input_router::KeyOwner::Terminal;
                let active = model.terminals.active.as_ref().map(|t| t.id);
                for id in clipboard_read_ids {
                    if let Some(term) = model.terminals.get_mut(id) {
                        term.service_clipboard_reads(allowed && active == Some(id));
                    }
                }
            }
            // A child TUI can request clipboard transfer over OSC 52 after
            // handling its own Ctrl+C. vt100's callback gives us the already
            // validated base64 bytes; forward them to the *outer* terminal,
            // not to Forge's local clipboard or the child's input stream.
            // Stdout's lock keeps each escape sequence from interleaving with
            // ratatui's frame writes.
            let clipboard = {
                let model = terminal_app.read();
                model
                    .terminals
                    .active
                    .as_ref()
                    .and_then(|t| t.take_clipboard_request())
                    .or_else(|| {
                        model
                            .terminals
                            .inactive()
                            .iter()
                            .find_map(|t| t.take_clipboard_request())
                    })
            };
            if let Some(data) = clipboard {
                use std::io::Write;
                let mut stdout = std::io::stdout().lock();
                let result = stdout
                    .write_all(b"\x1b]52;c;")
                    .and_then(|_| stdout.write_all(&data))
                    .and_then(|_| stdout.write_all(b"\x07"))
                    .and_then(|_| stdout.flush());
                drop(stdout);
                // OSC 52 has no clipboard-write acknowledgement from the host.
                terminal_app.write().show_terminal_copy_notice(
                    if result.is_ok() {
                        "Copy sent to clipboard"
                    } else {
                        "Clipboard unavailable"
                    },
                    result.is_err(),
                );
            }
            let changed = {
                let model = terminal_app.read();
                // Observe every attached session, including those in Files
                // or another workspace, before coalescing UI frames.
                for term in model
                    .terminals
                    .inactive()
                    .iter()
                    .chain(model.terminals.active.iter())
                {
                    term.agent_status();
                }
                let detached = model.detached_terminal_id();
                let main = model.main_terminal_id();
                let active = model.terminals.active.as_ref();
                let changed = |t: &embedded_terminal::EmbeddedTerminal| {
                    t.revision.load(std::sync::atomic::Ordering::Acquire) != t.drawn_revision
                        || (t.ended.load(std::sync::atomic::Ordering::Acquire) && t.is_focused())
                        || t.tab_title_changed()
                };
                if detached.is_some() {
                    // Only rendered sessions can trigger output-driven frames.
                    // The focused PTY and the other visible leaf are independent.
                    [detached, main]
                        .into_iter()
                        .flatten()
                        .filter_map(|id| model.terminals.get(id))
                        .any(changed)
                        || model.agent_badges_changed()
                        || model.group_chat_changed()
                } else {
                    active.is_some_and(|t| t.is_visible() && changed(t))
                        || model.agent_badges_changed()
                        || model.group_chat_changed()
                }
            };
            let image_ready = terminal_app.read().preview_state.image_worker.take_ready();
            if changed || image_ready {
                // A mutable state access is required to wake ratatui-kit;
                // merely acquiring a write guard does not trigger a frame.
                let mut model = terminal_app.write();
                if let Some(term) = &mut model.terminals.active {
                    if term.ended.load(std::sync::atomic::Ordering::Acquire) && term.is_focused() {
                        term.set_focused(false);
                        model.session.status = "Terminal session exited; press F8 to hide".into();
                    }
                }
                model.terminal_frame_epoch = model.terminal_frame_epoch.wrapping_add(1);
                drop(model);
                // Output floods must not starve input, Git, or the file browser.
                tokio::time::sleep(Duration::from_millis(33)).await;
            }
        }
    });
    // The shallow watcher cannot see every collapsed directory. A bounded,
    // low-frequency repository reconciliation runs independently of visibility
    // and even if watcher initialization fails.
    let freshness_app = app;
    hooks.use_future(async move {
        let mut enabled = freshness_app.read().workspace_enabled.subscribe();
        if enabled.wait_for(|enabled| *enabled).await.is_err() {
            return;
        }
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if freshness_app.read().periodic_git_status_due(Instant::now()) {
                freshness_app.write().tick_git_status_at(Instant::now());
            }
        }
    });
    // Watch only the root and the directories actually opened in the tree.
    // Registering Recursive on an entire Java/Node monorepo is synchronous in
    // notify/inotify and can block the Tokio UI thread for seconds/minutes,
    // leaving the Files panel stuck at "listing ...". Git metadata gets its
    // own shallow watch so stage/branch changes still refresh.
    let observed_app = app;
    hooks.use_future(async move {
        let mut enabled = observed_app.read().workspace_enabled.subscribe();
        if enabled.wait_for(|enabled| *enabled).await.is_err() {
            return;
        }
        use notify::{RecursiveMode, Watcher};
        use std::collections::HashSet;
        let (mailbox, mut receiver) = super::auto_refresh::WatchMailbox::new(256);
        let callback_mailbox = mailbox.clone();
        let mut watcher =
            match notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
                match result {
                    Ok(event) => callback_mailbox.offer(event),
                    Err(_) => callback_mailbox.mark_overflow(),
                }
            }) {
                Ok(watcher) => watcher,
                Err(error) => {
                    observed_app.write().session.status =
                        format!("File watcher unavailable: {error}");
                    return;
                }
            };
        let mut root = PathBuf::new();
        let mut watched = HashSet::<PathBuf>::new();
        loop {
            let (next_root, desired, git_watch, document_watch) = {
                let model = observed_app.read();
                let next_root = model.files.root().to_path_buf();
                let mut desired = HashSet::from([next_root.clone()]);
                // Listings exist only for expanded directories. No recursive
                // project walk is needed, even when node_modules contains
                // hundreds of thousands of nested subdirectories.
                for folder in &model.files.expanded {
                    if folder.starts_with(&next_root) && model.files.has_listing(folder) {
                        desired.insert(folder.clone());
                    }
                }
                let git_root = model
                    .scm
                    .status()
                    .as_ref()
                    .map(|s| s.repo_root.clone())
                    .filter(|p| next_root.starts_with(p))
                    .unwrap_or_else(|| next_root.clone());
                let git_watch = super::auto_refresh::GitWatchPaths::resolve(&git_root);
                if let Some(paths) = &git_watch {
                    desired.extend(paths.watch_directories());
                }
                let document_watch = model.watched_document(&git_root);
                if let Some(parent) = document_watch.as_deref().and_then(Path::parent) {
                    if parent.starts_with(&git_root) {
                        desired.insert(parent.to_path_buf());
                    }
                }
                (next_root, desired, git_watch, document_watch)
            };
            if root != next_root {
                for old in watched.drain() {
                    let _ = watcher.unwatch(&old);
                }
                root = next_root;
                // Discard queued events from the old workspace.
                while receiver.try_recv().is_ok() {}
                mailbox.take_overflow();
            }
            for old in watched.difference(&desired).cloned().collect::<Vec<_>>() {
                let _ = watcher.unwatch(&old);
                watched.remove(&old);
            }
            for new in desired.difference(&watched).cloned().collect::<Vec<_>>() {
                let mode = if git_watch
                    .as_ref()
                    .is_some_and(|paths| paths.recursive_refs_root(&new))
                {
                    RecursiveMode::Recursive // refs only, not .git/objects
                } else {
                    RecursiveMode::NonRecursive
                };
                if let Err(error) = watcher.watch(&new, mode) {
                    // A directory can disappear between the snapshot and
                    // registration. The next refresh will reconcile watches.
                    if new == root {
                        observed_app.write().session.status = format!("File watcher: {error}");
                    }
                } else {
                    watched.insert(new);
                }
            }
            tokio::select! {
                Some(first) = receiver.recv() => {
                    let mut changes = vec![first];
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    // A noisy build can continuously generate events. Bound the
                    // per-batch work, and fall back to a full reconciliation.
                    while changes.len() < 512 {
                        match receiver.try_recv() {
                            Ok(event) => changes.push(event),
                            Err(_) => break,
                        }
                    }
                    if changes.len() == 512 {
                        mailbox.mark_overflow();
                    }
                    let overflowed = mailbox.take_overflow();
                    let Some(change) = super::auto_refresh::watcher_change(
                        &root, git_watch.as_ref(), document_watch.as_deref(), &changes, overflowed,
                    ) else {
                        continue;
                    };
                    let mut model = observed_app.write();
                    if model.files.root() == root {
                        model.on_workspace_change(change);
                    }
                }
                _ = tokio::time::sleep(Duration::from_secs(1)) => {
                    let (blame_due, inline_due) = {
                        let model = observed_app.read();
                        (model.needs_blame_tick(), model.needs_inline_diff_tick())
                    };
                    if blame_due || inline_due {
                        let mut model = observed_app.write();
                        if blame_due {
                            model.tick_blame();
                        }
                        if inline_due {
                            model.tick_inline_diff();
                        }
                    }
                }
            }
        }
    });
    let (scheduler, pending_ids) = {
        let model = app.read();
        let mut ids: Vec<_> = model
            .files
            .pending_lists
            .iter()
            .map(|p| p.handle.id)
            .collect();
        if let Some(p) = &model.scm.pending_status {
            ids.push(p.handle.id);
        }
        (model.services.jobs.clone(), ids)
    };
    hooks.use_on_drop(move || {
        for id in &pending_ids {
            scheduler.cancel(*id);
        }
        for key in [
            "fs:preview",
            "git:diff",
            "git:write",
            "tools:read",
            "editor:load",
            "editor:syntax",
            "git:blame",
            "git:gutter",
            "git:overview",
            "git:blame-popup",
        ] {
            scheduler.cancel_key(key);
        }
    });
    // No idle polling: only ambiguous Escape fragments arm a deadline.
    let framing_app = app;
    let framing_notify = framing_app.read().outer_input_notify.clone();
    let mut framing_exit = hooks.use_exit();
    hooks.use_future(async move {
        loop {
            let deadline = framing_app.read().outer_input.deadline();
            if let Some(deadline) = deadline {
                tokio::select! {
                    _ = framing_notify.notified() => {}
                    _ = tokio::time::sleep_until(deadline.into()) => {
                        let mut model = framing_app.write();
                        let events = model.outer_input.expire(Instant::now());
                        for event in events {
                            dispatch_outer_event(&mut model, event);
                            if model.session.should_quit { break; }
                        }
                        if model.session.should_quit {
                            model.save_workspace_state();
                            framing_exit();
                        }
                    }
                }
            } else {
                framing_notify.notified().await;
            }
        }
    });
    let mut exit = hooks.use_exit();
    let editor_handoff = props.editor_handoff.clone();
    // App-owned modals must pass through the same framing and lifecycle
    // path as the desktop. Current-layer handlers would bypass this while
    // the kit's modal layer blocks the root. The commit composer alone
    // owns its draft locally and retains its dedicated layer.
    hooks.use_event_handler(EventScope::Global, EventPriority::High, move |event| {
        let mut model = app.write_no_update();
        if model.modal_owner() == Some(input_router::KeyOwner::Commit) {
            if matches!(event, Event::ClipboardResponse(_)) {
                model.outer_clipboard.cancel();
                return EventResult::Consumed;
            }
            return EventResult::Ignored;
        }
        let before = model.outer_input.deadline();
        let events = model.outer_input.push(event, Instant::now());
        if before != model.outer_input.deadline() {
            model.outer_input_notify.notify_one();
        }
        // A buffered or discarded fragment is consumed by Forge. Nothing
        // below may reinterpret its partial bytes as a keyboard event.
        let mut consumed = events.is_empty();
        for event in events {
            consumed |= dispatch_outer_event(&mut model, event);
            if model.session.should_quit {
                break;
            }
        }
        if !consumed {
            return EventResult::Ignored;
        }
        if let Some(handoff) = &editor_handoff {
            if let Some(resume) = tools::EditorResume::capture(&mut model) {
                *handoff.lock().expect("editor handoff") = Some(resume);
                exit();
            }
        }
        if model.session.should_quit {
            model.save_workspace_state();
            exit();
        }
        EventResult::Consumed
    });
    let mut editor_exit = hooks.use_exit();
    if let Some(handoff) = &props.editor_handoff {
        if let Some(resume) = tools::EditorResume::capture(&mut app.write_no_update()) {
            *handoff.lock().expect("editor handoff") = Some(resume);
            editor_exit();
        }
    }
    let model = app.read();
    // A standalone save-and-close can finish asynchronously without another key.
    if model.standalone_editor && model.session.should_quit {
        editor_exit();
    }
    // The kit renders once more before processing a requested exit. Restore
    // keyboard flags while the alternate screen is still active, including
    // external-editor handoffs. Test harnesses have no keyboard controller.
    if let Some(keyboard) = &props.keyboard_enhancement {
        let leaving = model.session.should_quit
            || props
                .editor_handoff
                .as_ref()
                .is_some_and(|handoff| handoff.lock().is_ok_and(|resume| resume.is_some()));
        if leaving {
            keyboard.disable();
        } else {
            keyboard.enable();
            keyboard.set_clipboard_mode(model.typing_owner() == input_router::KeyOwner::Terminal);
        }
    }
    input_trace::render(&model);
    let commit_open = model.session.commit_open;
    let menu_open = model.session.context_menu.is_some();
    let help_open = model.session.help_open;
    let tools_open = model.tools.panel.is_some();
    let tools_dropdown = model
        .tools
        .panel
        .as_ref()
        .is_some_and(|panel| panel.is_menu_dropdown());
    let editing_open = model.editing.active();
    let editor_in_preview = editing_open && model.editing.in_preview;
    let standalone_editor = model.standalone_editor;
    let keys_open = model.keys.open;
    let blame_open = model.blame.popup.is_some();
    let notifications_open = model.notifications_visible();
    let focus = model.session.focus;
    let terminal_size = hooks.use_terminal_size();
    let previous_area = hooks.use_previous_size();
    let width = if previous_area.width > 0 {
        previous_area.width
    } else {
        terminal_size.0
    };
    let height = if previous_area.height > 0 {
        previous_area.height
    } else {
        terminal_size.1
    };
    let agent_desktop = model.agent_desktop();
    let detached = false;
    let terminal_open = false;
    let main_terminal = false;
    let focus = if main_terminal {
        PaneFocus::Preview
    } else {
        focus
    };
    let terminal_maximized = agent_desktop
        && !detached
        && model
            .terminals
            .active
            .as_ref()
            .is_some_and(|t| t.is_visible() && t.maximized);
    let layout_state::PanePlan {
        dual,
        sidebar_width,
        terminal_height,
        split,
        show_list,
        show_preview,
        ..
    } = model.layout_state.plan(
        width,
        height,
        focus,
        terminal_open,
        terminal_maximized,
        activity_bar::activity_bar_width(),
    );
    let agent_sidebar_width = model.layout_state.agent_sidebar_width(width);
    let screen = (width, height);
    let tools_size = model
        .tools
        .panel
        .as_ref()
        .map(|panel| dialog::DialogSize::tools(panel, screen));
    let commit_size = dialog::DialogSize::commit(screen);
    drop(model);
    app.write_no_update().reset_rendered_hits(Rect::default());
    element!(PaletteProvider(palette: palette) {
        ContextProvider(value: Context::owned(app)) {
            View(flex_direction: Direction::Vertical) {
                if standalone_editor {
                    if editing_open { TextEditor() }
                } else if agent_desktop {
                    View(height: Constraint::Length(1)) {
                        NativePane(kind: PaneKind::Header)
                    }
                    View(height: Constraint::Min(0), flex_direction: Direction::Horizontal) {
                        if width >= 80 && height >= 20 {
                            View(width: Constraint::Length(agent_sidebar_width)) {
                                NativePane(kind: PaneKind::AgentSidebar)
                            }
                        }
                        View(width: Constraint::Min(0)) {
                            NativePane(kind: PaneKind::Terminal)
                        }
                    }
                    View(height: Constraint::Length(1)) {
                        NativePane(kind: PaneKind::Footer)
                    }
                } else if terminal_maximized {
                    View(height: Constraint::Min(0)) {
                        NativePane(kind: if main_terminal { PaneKind::MainTerminal } else { PaneKind::Terminal })
                    }
                } else {
                View(height: Constraint::Length(1)) {
                    NativePane(kind: PaneKind::Header)
                }
                View(flex_direction: Direction::Horizontal, height: Constraint::Min(0)) {
                    View(width: Constraint::Length(activity_bar::activity_bar_width().min(width))) {
                        NativePane(kind: PaneKind::ActivityBar)
                    }
                    if show_list {
                        View(width: if dual { Constraint::Length(sidebar_width) } else { Constraint::Percentage(100) }) {
                            NativePane(kind: PaneKind::Sidebar)
                        }
                    }
                    if dual && show_list {
                        View(width: Constraint::Length(1)) { NativePane(kind: PaneKind::Divider) }
                    }
                    if let Some(split) = split {
                        View(width: Constraint::Min(0), flex_direction: if split.axis == layout_state::SplitAxis::Columns { Direction::Horizontal } else { Direction::Vertical }) {
                            if split.terminal_first {
                                View(width: if split.axis == layout_state::SplitAxis::Columns { Constraint::Length(split.terminal_size) } else { Constraint::Percentage(100) },
                                     height: if split.axis == layout_state::SplitAxis::Rows { Constraint::Length(split.terminal_size) } else { Constraint::Percentage(100) }) {
                                    NativePane(kind: if detached { PaneKind::DetachedTerminal } else { PaneKind::Terminal })
                                }
                                View(width: if split.axis == layout_state::SplitAxis::Columns { Constraint::Length(1) } else { Constraint::Percentage(100) },
                                     height: if split.axis == layout_state::SplitAxis::Rows { Constraint::Length(1) } else { Constraint::Percentage(100) }) {
                                    NativePane(kind: PaneKind::TerminalDivider)
                                }
                            }
                            View(width: Constraint::Min(0), height: Constraint::Min(0)) {
                                NativePane(kind: if main_terminal { PaneKind::MainTerminal } else if editor_in_preview { PaneKind::Editor } else { PaneKind::Preview })
                            }
                            if !split.terminal_first {
                                View(width: if split.axis == layout_state::SplitAxis::Columns { Constraint::Length(1) } else { Constraint::Percentage(100) },
                                     height: if split.axis == layout_state::SplitAxis::Rows { Constraint::Length(1) } else { Constraint::Percentage(100) }) {
                                    NativePane(kind: PaneKind::TerminalDivider)
                                }
                                View(width: if split.axis == layout_state::SplitAxis::Columns { Constraint::Length(split.terminal_size) } else { Constraint::Percentage(100) },
                                     height: if split.axis == layout_state::SplitAxis::Rows { Constraint::Length(split.terminal_size) } else { Constraint::Percentage(100) }) {
                                    NativePane(kind: if detached { PaneKind::DetachedTerminal } else { PaneKind::Terminal })
                                }
                            }
                        }
                    } else if show_preview {
                        View(width: Constraint::Min(0)) {
                            NativePane(kind: if main_terminal { PaneKind::MainTerminal } else if editor_in_preview { PaneKind::Editor } else { PaneKind::Preview })
                        }
                    }
                }
                if terminal_height > 0 {
                    // A dedicated one-cell splitter prevents its drag gesture
                    // from being delivered to the child PTY or the preview.
                    View(height: Constraint::Length(1)) {
                        NativePane(kind: PaneKind::TerminalDivider)
                    }
                    View(height: Constraint::Length(terminal_height)) {
                        NativePane(kind: if detached { PaneKind::DetachedTerminal } else { PaneKind::Terminal })
                    }
                }
                View(height: Constraint::Length(if height >= 12 { 3 } else if height >= 5 { 2 } else { 1 })) {
                    NativePane(kind: PaneKind::Footer)
                }
                }
            }
            if menu_open {
                Modal(open: true, width: Constraint::Length(0), height: Constraint::Length(0)) {
                    Menu()
                }
            }
            if commit_open {
                Modal(open: true, width: Constraint::Length(commit_size.width), height: Constraint::Length(commit_size.height)) {
                    CommitEditor()
                }
            }
            if help_open && !keys_open {
                Modal(open: true, width: Constraint::Percentage(90), height: Constraint::Percentage(85)) {
                    Help()
                }
            }
            if tools_open && tools_dropdown {
                Modal(open: true, width: Constraint::Length(0), height: Constraint::Length(0),
                      style: Some(Style::default().remove_modifier(Modifier::DIM))) {
                    Tools()
                }
            }
            if tools_open && !tools_dropdown {
                Modal(open: true, width: Constraint::Length(tools_size.map_or(80, |s| s.width)), height: Constraint::Length(tools_size.map_or(15, |s| s.height))) {
                    Tools()
                }
            }
            if editing_open && !keys_open && !standalone_editor && !editor_in_preview {
                Modal(open: true, width: Constraint::Percentage(96), height: Constraint::Percentage(94)) {
                    TextEditor()
                }
            }
            if keys_open {
                Modal(open: true, width: Constraint::Percentage(92), height: Constraint::Percentage(90)) {
                    Help()
                }
            }
            if blame_open {
                Modal(open: true, width: Constraint::Percentage(88), height: Constraint::Percentage(84)) {
                    BlamePopup()
                }
            }
            if notifications_open {
                Modal(open: true, width: Constraint::Length(0), height: Constraint::Length(0),
                      style: Some(Style::default().remove_modifier(Modifier::DIM)), blocks_lower: Some(false)) {
                    NativePane(kind: PaneKind::Notifications)
                }
            }
        }
    })
}

#[component]
fn TextEditor() -> impl Into<AnyElement<'static>> {
    element!(NativePane(kind: PaneKind::Editor))
}

#[component]
fn Tools() -> impl Into<AnyElement<'static>> {
    element!(NativePane(kind: PaneKind::Tools))
}

#[path = "commit_composer.rs"]
mod commit_composer;
use commit_composer::CommitEditor;

#[component]
fn BlamePopup() -> impl Into<AnyElement<'static>> {
    element!(NativePane(kind: PaneKind::Blame))
}

#[component]
fn Menu() -> impl Into<AnyElement<'static>> {
    element!(NativePane(kind: PaneKind::Menu))
}

#[component]
fn Help() -> impl Into<AnyElement<'static>> {
    element!(NativePane(kind: PaneKind::Help))
}

#[derive(Default, Clone, Copy)]
enum PaneKind {
    Header,
    ActivityBar,
    #[default]
    Sidebar,
    Preview,
    Terminal,
    MainTerminal,
    DetachedTerminal,
    AgentSidebar,
    Divider,
    TerminalDivider,
    Footer,
    Menu,
    Help,
    Tools,
    Editor,
    Blame,
    Notifications,
}

// Semantic chrome surfaces, derived from the active theme once per pane.
// Preview and PTY cells retain their original background and content colors.
fn pane_palette(mut p: Palette, kind: PaneKind) -> Palette {
    let strength = match kind {
        PaneKind::ActivityBar => 24,
        PaneKind::Sidebar | PaneKind::AgentSidebar => 44,
        PaneKind::Header => 60,
        PaneKind::Footer => 52,
        _ => return p,
    };
    p.bg = mix_surface(p.bg, p.surface, strength);
    p
}

fn mix_surface(base: Color, surface: Color, percent: u16) -> Color {
    match (base, surface) {
        (Color::Rgb(r, g, b), Color::Rgb(sr, sg, sb)) => {
            let blend = |a: u8, b: u8| {
                ((u16::from(a) * (100 - percent) + u16::from(b) * percent) / 100) as u8
            };
            Color::Rgb(blend(r, sr), blend(g, sg), blend(b, sb))
        }
        _ => base,
    }
}

#[derive(Default, Props)]
struct NativePaneProps {
    kind: PaneKind,
}

/// Native bridges own no event loop or application lifetime. Kit computes their
/// area; drawing only updates viewport caches without scheduling another frame.
/// A compact 2-column file overview: markers next to the existing position thumb.
/// Only project known rows; no I/O or scanning occurs during drawing.
fn overview_marker_y(row: usize, total: usize, height: usize) -> usize {
    if height <= 1 || total <= 1 {
        return 0;
    }
    row.min(total - 1).saturating_mul(height - 1) / (total - 1)
}

fn draw_file_overview(frame: &mut Frame<'_>, area: Rect, model: &App, p: Palette) {
    if area.width < 3
        || area.height < 3
        || !matches!(model.preview_state.preview_mode, PreviewMode::File)
        || (model.markdown_available() && !model.preview_state.markdown_code)
    {
        return;
    }
    let total = model
        .overview_git_data()
        .map_or_else(|| model.preview_total_lines(), |(n, _)| n);
    let height = area.height as usize;
    if total <= height {
        return;
    }
    let x = area.right() - 2;
    let mut marks = vec![None; height];
    // Git and search use *source-line* coordinates across the entire file.
    // The preview's rendered rows can cover only the first 400 lines.
    let known_lines = model.overview_git_data().map(|(total, _)| total);
    if let Some((source_lines, git_marks)) = model.overview_git_data() {
        for &(line, color) in git_marks {
            if line > 0 {
                let y = overview_marker_y(line - 1, source_lines.max(1), height);
                marks[y] = Some(("▪", color));
            }
        }
    }
    if model.preview_state.find.open
        && !model.preview_state.find.query.is_empty()
        && model
            .preview_state
            .preview
            .as_ref()
            .is_some_and(|preview| preview.path == model.preview_state.find.path)
    {
        for hit in &model.preview_state.find.matches {
            let row = if let Some(source_lines) = known_lines {
                Some(overview_marker_y(
                    hit.line.saturating_sub(1),
                    source_lines.max(1),
                    height,
                ))
            } else {
                model
                    .preview_state
                    .presentation
                    .text_rows
                    .source_row_range(hit.line)
                    .map(|range| overview_marker_y(range.start, total, height))
            };
            if let Some(y) = row {
                marks[y] = Some(("•", Color::Yellow));
            }
        }
    }
    for (y, marker) in marks.into_iter().enumerate() {
        if let Some((symbol, color)) = marker {
            frame.buffer_mut()[(x, area.y + y as u16)]
                .set_symbol(symbol)
                .set_style(Style::default().fg(color).bg(p.bg));
        }
    }
}

struct NativePane {
    app: Option<State<App>>,
    kind: PaneKind,
    palette: Palette,
    // The modal owns input; the workspace behind it does not need to be
    // laid out and painted again for every editor keystroke.
    editor_backdrop: Option<(forge_theme::Theme, ratatui::buffer::Buffer)>,
}

impl Component for NativePane {
    type Props<'a> = NativePaneProps;
    fn new(props: &Self::Props<'_>) -> Self {
        Self {
            app: None,
            kind: props.kind,
            palette: Palette::default(),
            editor_backdrop: None,
        }
    }
    fn update(
        &mut self,
        props: &mut Self::Props<'_>,
        mut hooks: Hooks,
        updater: &mut ComponentUpdater,
    ) {
        let hooks = hooks.with_context_stack(updater.component_context_stack());
        self.app = Some(*hooks.use_context::<State<App>>());
        self.kind = props.kind;
        self.palette = hooks.use_palette();
    }
    fn draw(&mut self, drawer: &mut ComponentDrawer<'_, '_>) {
        let Some(app) = self.app else {
            return;
        };
        let mut model = app.write_no_update();
        let mut area = drawer.area;
        let p = pane_palette(self.palette, self.kind);
        let theme = bridge_theme(p);
        if matches!(self.kind, PaneKind::Notifications) {
            let mut theme = theme;
            let mut surface = p;
            surface.bg = p.surface;
            theme.menu_bg = bridge_theme(surface).bg;
            theme.danger = theme.git_deleted;
            theme.warning = theme.git_modified;
            let screen = drawer.frame.area();
            let footer = if model.standalone_editor || model.agent_desktop() {
                1
            } else if screen.height >= 12 {
                3
            } else {
                2
            };
            let bounds = Rect::new(
                screen.x,
                screen.y.saturating_add(1),
                screen.width,
                screen.height.saturating_sub(1 + footer),
            );
            model.session.toasts.draw(drawer.frame, bounds, &theme);
            return;
        }
        let cache_area = area.intersection(drawer.frame.area());
        let cache_backdrop = model.editing.active()
            && !model.editing.in_preview
            && matches!(
                self.kind,
                PaneKind::Header
                    | PaneKind::ActivityBar
                    | PaneKind::Sidebar
                    | PaneKind::Preview
                    | PaneKind::Terminal
                    | PaneKind::MainTerminal
                    | PaneKind::DetachedTerminal
                    | PaneKind::AgentSidebar
                    | PaneKind::Divider
                    | PaneKind::TerminalDivider
                    | PaneKind::Footer
            );
        if cache_backdrop {
            if let Some((cached_theme, cached)) = &self.editor_backdrop {
                if *cached_theme == theme && cached.area == cache_area {
                    copy_pane_cells(cached, drawer.frame.buffer_mut(), cache_area);
                    return;
                }
            }
        } else {
            self.editor_backdrop = None;
        }
        // Ratatui Reset is transparent to terminal background. Paint every
        // cell owned by a pane before drawing text, including blank rows.
        // This keeps all panels consistent across terminal color profiles.
        drawer
            .frame
            .buffer_mut()
            .set_style(area, Style::default().bg(p.bg).fg(p.fg));
        match self.kind {
            PaneKind::Header => {
                draw_workspace_header(drawer.frame, area, &mut model, p);
                model.layout_state.geometry.header = area;
            }
            PaneKind::AgentSidebar => {
                draw_agent_sidebar(drawer.frame, area, &mut model, p);
            }
            PaneKind::ActivityBar => {
                activity_bar::draw_activity_bar(drawer.frame, area, &mut model, p);
            }
            PaneKind::Sidebar => {
                area = activity_bar::draw_sidebar_heading(drawer.frame, area, &mut model, p);
                model.layout_state.geometry.list = area;
                if model.in_git_sidebar() {
                    let mut scroll = model.scm.scroll_scm;
                    let mut history_scroll = model.scm.history_scroll;
                    let mut sticky_headers = std::mem::take(&mut model.scm.sticky_headers);
                    let mut history_sticky = std::mem::take(&mut model.scm.history_sticky);
                    let rows = model.scm_rows();
                    let split = rows.history_split();
                    let expanded = matches!(
                        rows.get(split),
                        Some(ScmRow::HistorySection { expanded: true, .. })
                    );
                    let (top, separator, header, bottom) = git_sidebar_regions(
                        area,
                        split < rows.len(),
                        expanded,
                        model.scm.changes_percent,
                    );
                    let has_history = header.height > 0;
                    let (unstaged, staged) = model.scm_slices();
                    let focused = model.sidebar_focused();
                    let history = model.history_view();
                    let selected = model.scm.scm_selected;
                    let follow = model.scm.follow_selection;
                    let mut draw = |rect: Rect,
                                    slice: &[ScmRow],
                                    base: usize,
                                    scroll: &mut usize,
                                    sticky: &mut Vec<usize>| {
                        let local = selected
                            .checked_sub(base)
                            .filter(|i| *i < slice.len())
                            .unwrap_or(usize::MAX);
                        draw_scm_sidebar_indexed(
                            drawer.frame,
                            rect,
                            &theme,
                            &mut StagingState {
                                unstaged,
                                staged,
                                expanded_unstaged: model.scm.expanded(StagingColumn::Unstaged),
                                expanded_staged: model.scm.expanded(StagingColumn::Staged),
                                history: &history,
                                selected: local,
                                scroll,
                                focused,
                                sticky_scroll: model.config.tree_sticky_scroll,
                                compact_folders: model.config.compact_folders,
                                follow_selection: follow && local != usize::MAX,
                                sticky_headers: sticky,
                            },
                            slice,
                            |i| rows.parent_in_slice(base, i),
                        )
                    };
                    let mut layout = draw(top, &rows[..split], 0, &mut scroll, &mut sticky_headers);
                    if has_history {
                        draw(
                            header,
                            &rows[split..split + 1],
                            split,
                            &mut 0,
                            &mut Vec::new(),
                        );
                        if expanded && bottom.height > 0 {
                            draw(
                                bottom,
                                &rows[split + 1..],
                                split + 1,
                                &mut history_scroll,
                                &mut history_sticky,
                            );
                        } else {
                            history_sticky.clear();
                        }
                    }
                    layout.area = area;
                    layout.inner = top;
                    model.scm.sticky_headers = sticky_headers;
                    model.scm.history_sticky = history_sticky;
                    model.scm.scroll_scm = scroll;
                    model.scm.history_scroll = history_scroll;
                    model.layout_state.geometry.staging = layout;
                    model.layout_state.geometry.list_inner = top;
                    model.layout_state.geometry.git_history_header = header;
                    model.layout_state.geometry.git_history_body = bottom;
                    model.layout_state.geometry.git_history_divider = separator;
                    Splitter::draw(
                        drawer.frame,
                        separator,
                        SplitterAxis::GitHistory,
                        model
                            .layout_state
                            .splitter
                            .highlighted(SplitterAxis::GitHistory),
                        p.border,
                        p.accent,
                    );
                    let lane = Rect::new(
                        bottom.right().saturating_sub(1),
                        bottom.y,
                        u16::from(bottom.width > 0),
                        bottom.height,
                    );
                    let bar = VerticalScrollbar::new(
                        lane,
                        history_scroll,
                        rows.len().saturating_sub(split + 1),
                    );
                    model.layout_state.geometry.git_history_scrollbar = if bar.geometry().is_some()
                    {
                        lane
                    } else {
                        Rect::default()
                    };
                    bar.draw(
                        drawer.frame,
                        p.bg,
                        p.border,
                        scrollbar_thumb(&model, p, lane, ScrollbarTarget::GitHistory),
                    );
                } else {
                    let mut scroll = model.files.scroll;
                    let mut sticky_headers = std::mem::take(&mut model.files.sticky_headers);
                    let sticky_scroll = model.config.tree_sticky_scroll;
                    let inner = draw_file_list(
                        drawer.frame,
                        area,
                        &theme,
                        &mut FileListState {
                            rows: &model.files.visible,
                            selected: model.files.selected,
                            scroll: &mut scroll,
                            git: model.scm.status().as_ref(),
                            focused: model.sidebar_focused(),
                            sticky_scroll,
                            follow_selection: model.files.follow_selection,
                            sticky_headers: &mut sticky_headers,
                        },
                    );
                    model.files.sticky_headers = sticky_headers;
                    model.layout_state.geometry.list_inner = inner;
                    model.files.scroll = scroll;
                }
                draw_marks(drawer.frame, &model, p);
                let (first, total) = if model.in_git_sidebar() {
                    (
                        model.scm.scroll_scm,
                        model
                            .scm_rows()
                            .iter()
                            .position(|r| matches!(r, ScmRow::HistorySection { .. }))
                            .unwrap_or_else(|| model.scm_rows().len()),
                    )
                } else {
                    (model.files.scroll, model.files.visible.len())
                };
                let body = model.layout_state.geometry.list_inner;
                let lane = Rect::new(
                    body.right().saturating_sub(1),
                    body.y,
                    u16::from(body.width > 0),
                    body.height,
                );
                let bar = VerticalScrollbar::new(lane, first, total);
                model.layout_state.geometry.sidebar_scrollbar = if bar.geometry().is_some() {
                    lane
                } else {
                    Rect::default()
                };
                bar.draw(
                    drawer.frame,
                    p.bg,
                    p.border,
                    scrollbar_thumb(&model, p, lane, ScrollbarTarget::Sidebar),
                );
            }
            PaneKind::Preview => {
                model.commit_file_links.clear();
                model.layout_state.geometry.preview = area;
                // This region belongs to the last painted preview, not to the
                // previous file, diff, or wrap setting.
                model.layout_state.geometry.preview_horizontal_scrollbar = Rect::default();
                model.layout_state.geometry.preview_horizontal_max = 0;
                area = draw_workspace_tab_strip(drawer.frame, area, &mut model, p);
                area = draw_preview_heading(drawer.frame, area, &mut model, p);
                if commit_detail::draw(drawer.frame, area, &mut model, p) {
                    model.layout_state.geometry.overview_ruler = Rect::default();
                    model.layout_state.geometry.preview_scrollbar = Rect::default();
                    model.layout_state.geometry.file_find_rect = Rect::default();
                } else {
                    // A 3-column focus ruler, not a code minimap: preserve source width.
                    let ruler_area = if model.config.show_overview_ruler
                        && area.width >= 36
                        && area.height >= 5
                        && matches!(model.preview_state.preview_mode, PreviewMode::File)
                        && (!model.markdown_available() || model.preview_state.markdown_code)
                        && matches!(
                            model.preview_state.preview.as_ref().map(|p| &p.content),
                            Some(PreviewContent::Text { .. })
                        ) {
                        let sidebar = Rect::new(area.right() - 3, area.y, 3, area.height);
                        area.width -= 3;
                        Some(sidebar)
                    } else {
                        None
                    };
                    // Without the overview ruler, reserve a separate one-cell lane.
                    // Drawing a scrollbar over the preview truncates CJK/diff text
                    // and can leave half of a wide glyph behind the scrollbar.
                    let scrollbar_lane = if ruler_area.is_none() && area.width > 3 {
                        let lane = Rect::new(area.right() - 1, area.y, 1, area.height);
                        area.width -= 1;
                        Some(lane)
                    } else {
                        None
                    };
                    // The navigation ruler owns three terminal columns. Source
                    // wrapping, Blame cursor validation and code rendering MUST
                    // all use the same effective width. Comparing against the
                    // original full pane erased clicked Blame on every redraw.
                    let previous_width = model.preview_state.presentation.text_rows.width();
                    let clicked_source = if previous_width != area.width
                        || model.preview_state.presentation.text_rows.wrap_enabled()
                            != model.config.wrap_code
                    {
                        model.blame.cursor.as_ref().and_then(|(path, row, scroll)| {
                            (Some(path) == model.preview_state.preview.as_ref().map(|p| &p.path)
                                && *scroll == model.preview_state.presentation.preview_scroll)
                                .then(|| {
                                    model
                                        .preview_state
                                        .presentation
                                        .text_rows
                                        .source_line_at(*row)
                                })
                                .flatten()
                                .map(|line| (path.clone(), line, *scroll))
                        })
                    } else {
                        None
                    };
                    // Rebuild source-row mapping before asking whether inline
                    // Blame has a line to show. A same-file external refresh
                    // clears this cache; querying attribution first would hide
                    // its status row for one frame, expand the text viewport,
                    // and permanently clamp a reader positioned at EOF.
                    if model.config.git.blame.show_inline
                        && !model.preview_state.preview_loading
                        && matches!(model.preview_state.preview_mode, PreviewMode::File)
                    {
                        let wrap = model.config.wrap_code;
                        model
                            .preview_state
                            .prepare_source_rows(&theme, area.width, wrap);
                        if let Some((path, source, _)) = clicked_source {
                            model.blame.cursor = Some((
                                path,
                                model
                                    .preview_state
                                    .presentation
                                    .text_rows
                                    .source_to_row(source),
                                model.preview_state.presentation.preview_scroll,
                            ));
                        }
                    }
                    let blame_bar = if model.config.git.blame.show_inline
                        && model.current_blame().is_some()
                        && area.height > 1
                    {
                        let bar = Rect::new(area.x, area.bottom() - 1, area.width, 1);
                        area.height -= 1;
                        Some(bar)
                    } else {
                        None
                    };
                    let markdown_available = model.markdown_available();
                    let hint = if model.preview_state.needs_empty_diff_hint() {
                        model.empty_diff_hint()
                    } else {
                        ""
                    };
                    let diff_find = model.preview_state.find.open && model.preview_state.find.diff;
                    let find_area = if diff_find && area.height > 5 {
                        let bar = Rect::new(area.x, area.y, area.width, 4);
                        area.y += bar.height;
                        area.height -= bar.height;
                        Some(bar)
                    } else {
                        None
                    };
                    let wrap = model.config.wrap_code;
                    let root = model.files.root().to_path_buf();
                    let preview_state::PreviewFrame {
                        inner,
                        scroll,
                        horizontal_bar,
                    } = model.preview_state.render_frame(
                        drawer.frame,
                        area,
                        &theme,
                        &root,
                        markdown_available,
                        hint,
                        wrap,
                    );
                    model.layout_state.geometry.preview_inner = inner;
                    let mut image_visible = false;
                    if !model.preview_state.preview_loading
                        && matches!(model.preview_state.preview_mode, PreviewMode::File)
                    {
                        if let Some(preview) = model.preview_state.preview.as_ref() {
                            if let forge_fs::PreviewContent::Binary { size, .. } = &preview.content
                            {
                                image_visible = image_preview::draw_if_image(
                                    &model.preview_state.image_worker,
                                    model.terminal_notify.clone(),
                                    model.preview_state.image_revision,
                                    drawer.frame.buffer_mut(),
                                    inner,
                                    &preview.path,
                                    *size,
                                    p.bg,
                                    p.fg_dim,
                                    p.accent,
                                    model.modal_open(),
                                );
                            }
                        }
                    }
                    if !image_visible {
                        model.preview_state.image_worker.clear();
                    }
                    if let Some(bar) = blame_bar {
                        draw_inline_blame(drawer.frame, inner, bar, &model, p);
                    }
                    workspace::draw_hunk_explain(drawer.frame, inner, &mut model, p);
                    model.draw_inline_diff(drawer.frame, inner);
                    model.layout_state.geometry.file_find_rect = Rect::default();
                    if model.preview_state.find.open {
                        super::file_find_ui::highlight_file_find_matches(
                            drawer.frame,
                            inner,
                            &model,
                            &theme,
                        );
                        model.layout_state.geometry.file_find_rect =
                            super::file_find_ui::draw_file_find_bar(
                                drawer.frame,
                                find_area.unwrap_or(inner),
                                &mut model,
                                p,
                            );
                    }
                    if let Some(ruler) = ruler_area {
                        // Clear the dedicated lane, then show search/Git locations and viewport.
                        for y in ruler.y..ruler.bottom() {
                            for x in ruler.x..ruler.right() {
                                drawer.frame.buffer_mut()[(x, y)]
                                    .set_symbol(" ")
                                    .set_style(Style::default().bg(p.bg));
                            }
                        }
                        draw_file_overview(drawer.frame, ruler, &model, p);
                        if let Some((source_total, _)) = model.overview_git_data() {
                            let first_line = model
                                .preview_state
                                .presentation
                                .text_rows
                                .source_line_at(scroll)
                                .unwrap_or(1)
                                .saturating_sub(1);
                            VerticalScrollbar::new(ruler, first_line, source_total).draw(
                                drawer.frame,
                                p.bg,
                                p.border,
                                scrollbar_thumb(&model, p, ruler, ScrollbarTarget::Preview),
                            );
                        } else {
                            VerticalScrollbar::new(ruler, scroll, model.preview_total_lines())
                                .draw(
                                    drawer.frame,
                                    p.bg,
                                    p.border,
                                    scrollbar_thumb(&model, p, ruler, ScrollbarTarget::Preview),
                                );
                        }
                        model.layout_state.geometry.overview_ruler = ruler;
                        model.layout_state.geometry.preview_scrollbar = Rect::default();
                    } else {
                        model.layout_state.geometry.overview_ruler = Rect::default();
                        if let Some(lane) = scrollbar_lane {
                            // Match the actual viewport after optional bottom bars.
                            let lane = Rect::new(lane.x, inner.y, lane.width, inner.height);
                            let total = model.preview_total_lines();
                            if VerticalScrollbar::new(lane, scroll, total)
                                .geometry()
                                .is_some()
                            {
                                model.layout_state.geometry.preview_scrollbar = lane;
                                VerticalScrollbar::new(lane, scroll, total).draw(
                                    drawer.frame,
                                    p.bg,
                                    p.border,
                                    scrollbar_thumb(&model, p, lane, ScrollbarTarget::Preview),
                                );
                            } else {
                                model.layout_state.geometry.preview_scrollbar = Rect::default();
                            }
                        } else {
                            model.layout_state.geometry.preview_scrollbar = Rect::default();
                        }
                    }
                    if let Some((bar, max_x)) = horizontal_bar {
                        let scrollbar = HorizontalScrollbar::new(
                            bar,
                            model.preview_state.presentation.preview_scroll_x,
                            (bar.width as usize).saturating_add(max_x),
                        );
                        if scrollbar.geometry().is_some() {
                            model.layout_state.geometry.preview_horizontal_scrollbar = bar;
                            model.layout_state.geometry.preview_horizontal_max = max_x;
                            scrollbar.draw(
                                drawer.frame,
                                p.bg,
                                p.border,
                                scrollbar_thumb(&model, p, bar, ScrollbarTarget::PreviewHorizontal),
                            );
                        }
                    }
                }
            }
            PaneKind::Divider => {
                model.layout_state.geometry.sidebar_divider = area;
                Splitter::draw(
                    drawer.frame,
                    area,
                    SplitterAxis::Vertical,
                    model
                        .layout_state
                        .splitter
                        .highlighted(SplitterAxis::Vertical),
                    p.border,
                    p.accent,
                );
            }
            PaneKind::TerminalDivider => {
                model.layout_state.geometry.terminal_divider = area;
                let axis = if area.width == 1 && area.height > 1 {
                    SplitterAxis::TerminalVertical
                } else {
                    SplitterAxis::Horizontal
                };
                Splitter::draw(
                    drawer.frame,
                    area,
                    axis,
                    model.layout_state.splitter.highlighted(axis),
                    p.border,
                    p.accent,
                );
            }
            PaneKind::Terminal | PaneKind::MainTerminal => {
                if model.active_group_chat().is_some() && matches!(self.kind, PaneKind::Terminal) {
                    group_chat::draw(drawer.frame, area, &mut model, p);
                    return;
                }
                let inner = if matches!(self.kind, PaneKind::MainTerminal) {
                    let body = draw_workspace_tab_strip(drawer.frame, area, &mut model, p);
                    if model.detached_terminal_id().is_some() {
                        body
                    } else {
                        terminal_tabs::draw_terminal_bar(drawer.frame, body, &mut model, p, false)
                    }
                } else {
                    let window = drawer.frame.area();
                    if model.agent_desktop() && window.width >= 80 && window.height >= 20 {
                        terminal_tabs::draw_agent_session_header(drawer.frame, area, &mut model, p)
                    } else {
                        terminal_tabs::draw_tab_strip(drawer.frame, area, &mut model, p)
                    }
                };
                // Cursor ownership follows exactly the normal text-input route;
                // dialogs, editors and active find inputs must never inherit it.
                let id = if matches!(self.kind, PaneKind::MainTerminal) {
                    model.main_terminal_id()
                } else {
                    model
                        .terminals
                        .active
                        .as_ref()
                        .filter(|term| {
                            !model.agent_desktop()
                                || (term.is_visible()
                                    && model.agent_session_ids().contains(&term.id))
                        })
                        .map(|term| term.id)
                };
                if model.agent_desktop() && id.is_none() {
                    drawer.frame.render_widget(
                        Paragraph::new(
                            "No sessions in this project.  + / F8: New shell  |  ▾: Choose profile",
                        )
                        .style(Style::default().fg(p.fg_dim)),
                        inner,
                    );
                }
                let owns_keyboard = model.typing_owner() == input_router::KeyOwner::Terminal
                    && model.terminals.active.as_ref().map(|term| term.id) == id;
                if let Some(id) = id {
                    model.tab_interaction.record_terminal(id, inner);
                }
                if let Some(term) = id.and_then(|id| model.terminals.get_mut(id)) {
                    // The child PTY's default colors belong to the outer terminal, not
                    // Forge's theme. Explicit ANSI/RGB colors still come from vt100.
                    term.render(
                        drawer.frame,
                        inner,
                        Color::Reset,
                        Color::Reset,
                        owns_keyboard,
                    );
                }
                terminal_tabs::draw_copy_notice(drawer.frame, inner, &model, p);
                terminal_tabs::draw_tab_tooltip(drawer.frame, area, &model, p);
            }
            PaneKind::DetachedTerminal => {
                if let Some(id) = model.detached_terminal_id() {
                    let focused = model
                        .terminals
                        .active
                        .as_ref()
                        .is_some_and(|term| term.id == id && term.is_focused());
                    let label = model
                        .terminals
                        .get(id)
                        .map(|term| format!(" 1 {} ", term.draw_tab_title()))
                        .unwrap_or_default();
                    let header = Rect::new(area.x, area.y, area.width, area.height.min(1));
                    let close = header.width.min(3);
                    let body = Rect::new(
                        header.x,
                        header.y,
                        header.width.saturating_sub(close),
                        header.height,
                    );
                    let normal =
                        Style::default()
                            .fg(p.fg)
                            .bg(if focused { p.selection } else { p.bg });
                    let hover = Style::default().fg(p.on_accent).bg(p.accent);
                    let style = if model
                        .tab_interaction
                        .dragging(tab_group::TabKey::Terminal(id))
                    {
                        hover
                    } else {
                        normal
                    };
                    model.workspace_tab_hits.draw_text(
                        drawer.frame,
                        body,
                        workspace_tabs::TabAction::ActivateTerminal(id),
                        &label,
                        style,
                        hover,
                    );
                    model.workspace_tab_hits.draw_text(
                        drawer.frame,
                        Rect::new(body.right(), header.y, close, header.height),
                        workspace_tabs::TabAction::CloseTerminal(id),
                        " × ",
                        normal,
                        hover,
                    );
                    let inner = Rect::new(
                        area.x,
                        area.y.saturating_add(1),
                        area.width,
                        area.height.saturating_sub(1),
                    );
                    let owns_keyboard =
                        focused && model.typing_owner() == input_router::KeyOwner::Terminal;
                    model.tab_interaction.record_terminal(id, inner);
                    if let Some(term) = model.terminals.get_mut(id) {
                        term.render(
                            drawer.frame,
                            inner,
                            Color::Reset,
                            Color::Reset,
                            owns_keyboard,
                        );
                    }
                }
            }
            PaneKind::Footer => {
                if model.agent_desktop() {
                    let status = model
                        .session
                        .persistence_error
                        .as_ref()
                        .unwrap_or(&model.session.status);
                    let failure = model.session.persistence_error.is_some()
                        || status.starts_with("Cannot launch ")
                        || status.starts_with("Cannot close group:")
                        || status.starts_with("Cannot close session:")
                        || status.starts_with("Session changed; reopen its menu")
                        || status.starts_with("Cannot configure Orchestrator:")
                        || status.starts_with("Orchestrator requires persistent")
                        || status.starts_with("Terminal:")
                        || status.starts_with("Global live session limit:")
                        || status.starts_with("Cannot restore terminal:")
                        || status.starts_with("Cannot reattach")
                        || status.starts_with("Cannot discover runtime")
                        || status.starts_with("Cannot terminate runtime")
                        || status.starts_with("Cannot forget saved record");
                    let lifecycle_notice = status.starts_with("Session restarted")
                        || status.starts_with("Session duplicated")
                        || status.starts_with("Saved record forgotten")
                        || status.starts_with("Opened retained terminal archive")
                        || status.starts_with("Reattached original terminal")
                        || status.starts_with("Closed group ")
                        || status.starts_with("Closed retained session")
                        || status.starts_with("Replacement created")
                        || status.ends_with("· role configured; no prompt sent");
                    let footer = if failure || lifecycle_notice {
                        fit_label(&format!(" {status}"), area.width as usize, false)
                    } else if model.active_group_chat().is_some() {
                        " F8: Files  |  Esc: Agent  |  Alt+1..8: Switch  |  PgUp/PgDn: History"
                            .into()
                    } else {
                        " Alt+Shift+Left / F8: Files  |  + New  |  Ctrl+Shift+W: Close  |  Alt+1..8: Switch".into()
                    };
                    drawer.frame.render_widget(
                        Paragraph::new(footer).style(Style::default().fg(if failure {
                            p.warning
                        } else {
                            p.fg_dim
                        })),
                        area,
                    );
                    model.layout_state.geometry.footer = area;
                    if !model.modal_open() {
                        if let Some((anchor, desktop::AgentAction::Select(id))) =
                            model.agent_hits.hovered()
                        {
                            if let Some(term) = model.terminals.get(id) {
                                let title = term.display_title();
                                if unicode_width::UnicodeWidthStr::width(title.as_str()) + 7
                                    > anchor.width as usize
                                {
                                    forge_ui::Tooltip::new(&title)
                                        .placement(forge_ui::TooltipPlacement::Right)
                                        .draw(
                                            drawer.frame,
                                            anchor,
                                            drawer.frame.area(),
                                            Style::default().fg(p.fg).bg(p.bg),
                                            Style::default().fg(p.border),
                                        );
                                }
                            }
                        }
                    }
                    return;
                }
                let (branch, sync) = draw_workspace_footer(drawer.frame, area, &model, p);
                model.layout_state.geometry.git_branch_status = branch;
                model.layout_state.geometry.git_sync_status = sync;
                model.layout_state.geometry.footer = area;
                model.layout_state.geometry.hotkeys = Rect::new(
                    area.x,
                    area.bottom().saturating_sub(1),
                    area.width,
                    area.height.min(1),
                );
                activity_bar::draw_workspace_tooltip(drawer.frame, &model, p);
            }
            PaneKind::Menu => {
                if let Some(menu) = &mut model.session.context_menu {
                    forge_ui::draw_context_menu(drawer.frame, &theme, menu);
                    area = menu.area;
                }
            }
            PaneKind::Help => {
                if model.keys.open {
                    keybindings::draw(drawer.frame, area, &model.keys, p);
                    return;
                }
                draw_help_guide(drawer.frame, area, &mut model, p);
            }
            PaneKind::Tools => draw_tools(drawer.frame, area, &mut model, p),
            PaneKind::Editor => {
                if model.editing.in_preview {
                    // Editable documents occupy the same workbench tab group
                    // as passive previews. Paint their tabs before the editor
                    // clears its body; retain the outer hit rectangle so tab
                    // clicks can hand focus to the shared navigation router.
                    model.layout_state.geometry.preview = area;
                    area = draw_workspace_tab_strip(drawer.frame, area, &mut model, p);
                }
                editor::draw_editor(drawer.frame, area, &mut model, p);
            }
            PaneKind::Blame => draw_blame_popup(drawer.frame, area, &mut model, p),
            PaneKind::Notifications => unreachable!(),
        }
        model.layout_state.geometry.window = drawer.frame.area();
        model.layout_state.geometry.dual_pane = drawer.frame.area().width >= 80;
        // Return terminal-default surfaces to Reset after the RGB-only bridge.
        let base_bg = forge_ui::to_color(theme.panel_bg);
        let base_fg = forge_ui::to_color(theme.fg);
        let selection_bg = forge_ui::to_color(theme.selection_bg);
        let selection_fg = forge_ui::to_color(theme.selection_fg);
        area = area.intersection(drawer.frame.area());
        let buffer = drawer.frame.buffer_mut();
        for y in area.y..area.bottom() {
            for x in area.x..area.right() {
                let cell = &mut buffer[(x, y)];
                if cell.bg == base_bg {
                    cell.set_bg(p.bg);
                }
                if cell.bg == selection_bg && cell.fg == selection_fg {
                    cell.set_fg(p.on_accent);
                } else if cell.fg == base_fg {
                    cell.set_fg(p.fg);
                }
            }
        }
        if cache_backdrop {
            let mut cached = ratatui::buffer::Buffer::empty(cache_area);
            copy_pane_cells(buffer, &mut cached, cache_area);
            self.editor_backdrop = Some((theme, cached));
        }
    }
}

fn copy_pane_cells(
    source: &ratatui::buffer::Buffer,
    target: &mut ratatui::buffer::Buffer,
    area: Rect,
) {
    for y in area.y..area.bottom() {
        if area.width > 0 {
            let source_start = source.index_of(area.x, y);
            let target_start = target.index_of(area.x, y);
            let width = area.width as usize;
            target.content[target_start..target_start + width]
                .clone_from_slice(&source.content[source_start..source_start + width]);
        }
    }
}

// Keep the component tree and layout here; drawing implementations live in
// independent modules so UI changes stay scoped to their specific panel.
mod decorations;
mod footer;
mod help_guide;
mod path_picker;
mod preview_content;
mod tools_panel;
mod workspace;

pub(crate) use decorations::draw_blame_attribution;
pub(crate) use decorations::draw_blame_popup;
use decorations::*;
use footer::*;
use help_guide::*;
pub(crate) use preview_content::bridge_theme;
use preview_content::*;
use tools_panel::*;
use workspace::*;

#[cfg(test)]
mod tests;
