//! Tool panel key and row actions; does not own Git or filesystem mutations.
use super::*;

impl App {
    pub(crate) fn handle_tools_key(&mut self, key: KeyEvent) {
        let Some(panel) = &mut self.tools.panel else {
            return;
        };
        // Confirmations exclusively own input; only an explicit accept or
        // cancel may dismiss them. In particular F4 / letters / modified
        // Enter cannot open another panel or reach the underlying PTY.
        if let PanelKind::Confirm(operation) = &panel.kind {
            match (key.code, key.modifiers) {
                (KeyCode::Esc, KeyModifiers::NONE)
                | (KeyCode::Char('c' | 'C'), KeyModifiers::CONTROL) => {
                    self.tools.after = None;
                    self.back_tools();
                }
                (KeyCode::Enter, KeyModifiers::NONE) => {
                    let operation = operation.clone();
                    let after = self.tools.after.take();
                    self.start_tool_operation(operation, after);
                }
                _ => {}
            }
            return;
        }
        if key.code == KeyCode::Esc {
            self.back_tools();
            return;
        }
        if key.code == KeyCode::F(4) && key.modifiers.is_empty() {
            self.keys.open = true;
            return;
        }
        if self.search_clipboard_key(key) {
            return;
        }
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.close_tools();
            return;
        }
        if self.handle_path_picker_key(key) {
            return;
        }
        let Some(panel) = &mut self.tools.panel else {
            return;
        };
        if panel.is_menu_dropdown() && key.modifiers.is_empty() {
            match key.code {
                KeyCode::Left => {
                    if let Some(menu) = panel.menu {
                        self.open_command_menu(menu.adjacent(-1));
                        return;
                    }
                }
                KeyCode::Right => {
                    if let Some(menu) = panel.menu {
                        self.open_command_menu(menu.adjacent(1));
                        return;
                    }
                }
                _ => {}
            }
        }
        if matches!(panel.kind, PanelKind::Content) && key.modifiers == KeyModifiers::ALT {
            match key.code {
                KeyCode::Char('r' | 'R') => panel.regex = !panel.regex,
                KeyCode::Char('w' | 'W') => panel.whole_word = !panel.whole_word,
                KeyCode::Char('c' | 'C') => panel.match_case = !panel.match_case,
                _ => return,
            }
            panel.update_search_title();
            self.reload_tools();
            return;
        }
        let is_refresh = !matches!(panel.kind, PanelKind::Prompt(_) | PanelKind::Confirm(_))
            && self.keys.remap(key, false).is_some_and(|remapped| {
                matches!(remapped.code, KeyCode::Char('r' | 'R'))
                    && remapped.modifiers == KeyModifiers::CONTROL
            });
        if is_refresh {
            self.request_list();
            self.request_status();
            self.reload_tools();
            return;
        }
        let input_mode = panel.is_input();
        if matches!(key.code, KeyCode::Up | KeyCode::Down)
            || (!input_mode && matches!(key.code, KeyCode::Char('j') | KeyCode::Char('k')))
        {
            let delta = if matches!(key.code, KeyCode::Up | KeyCode::Char('k')) {
                -1
            } else {
                1
            };
            let previous = panel.selected;
            panel.select_row(panel.selected.saturating_add_signed(delta));
            if matches!(panel.kind, PanelKind::Content) && panel.selected != previous {
                panel.search_selection_touched = true;
            }
            self.request_search_context();
            return;
        }
        if matches!(key.code, KeyCode::PageDown | KeyCode::PageUp) {
            let delta: isize = if key.code == KeyCode::PageDown { 1 } else { -1 };
            if key.modifiers.contains(KeyModifiers::CONTROL) || panel.rows.is_empty() {
                if delta > 0 {
                    panel.scroll = panel.scroll.saturating_add(10).min(panel.scroll_limit);
                } else {
                    panel.scroll = panel.scroll.saturating_sub(10);
                }
            } else {
                let previous = panel.selected;
                panel.select_row(panel.selected.saturating_add_signed(
                    delta * panel.page_size().saturating_sub(1).max(1) as isize,
                ));
                if matches!(panel.kind, PanelKind::Content) && panel.selected != previous {
                    panel.search_selection_touched = true;
                }
                self.request_search_context();
            }
            return;
        }
        if !input_mode && matches!(key.code, KeyCode::Home | KeyCode::End) {
            let next = if key.code == KeyCode::Home {
                0
            } else {
                panel.rows.len().saturating_sub(1)
            };
            let previous = panel.selected;
            panel.select_row(next);
            if matches!(panel.kind, PanelKind::Content) && panel.selected != previous {
                panel.search_selection_touched = true;
            }
            self.request_search_context();
            return;
        }
        let kind = panel.kind.clone();
        let selected = panel.rows.get(panel.selected).map(|r| r.value.clone());
        if key.code == KeyCode::Char(' ') && matches!(kind, PanelKind::Settings) {
            if let Some(value) = selected {
                self.activate_tool_row(kind, value);
            }
            return;
        }
        if key.code == KeyCode::Char('O') && matches!(kind, PanelKind::Workspaces) {
            self.open_workspace_picker();
            return;
        }
        if key.code == KeyCode::Enter {
            match kind {
                PanelKind::Prompt(action) => {
                    let value = panel.input.value().to_owned();
                    self.submit_prompt(action, value);
                }
                _ => {
                    if let Some(value) = selected {
                        self.activate_tool_row(kind, value);
                    }
                }
            }
            return;
        }
        if input_mode {
            let old = panel.input.value().to_owned();
            if !panel.edit_search_query(key) {
                panel.input.handle_event(&crossterm::event::Event::Key(key));
            }
            if panel.input.value() != old && !matches!(kind, PanelKind::Prompt(_)) {
                self.reload_tools();
            }
            return;
        }
        // Do not reinterpret an unhandled Ctrl/Alt chord as a plain letter
        // action (e.g. Ctrl+Shift+W must not trigger a Worktree action).
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return;
        }
        self.tool_action_key(kind, selected, key.code);
    }

    pub(crate) fn activate_tool_row(&mut self, kind: PanelKind, value: RowValue) {
        match value {
            RowValue::AgentProfile(id) => self.edit_agent_profile(id),
            RowValue::Command(c) => {
                // File commands must never target a hidden Files selection.
                if self.agent_desktop()
                    && !matches!(
                        c,
                        Command::Settings
                            | Command::ShortcutSettings
                            | Command::Sessions
                            | Command::PasteImageFile
                    )
                    && self.tools.panel.as_ref().is_some_and(|p| p.menu.is_some())
                {
                    self.close_tools();
                    self.switch_desktop(desktop::Desktop::Files);
                    if self.agent_desktop() {
                        return;
                    }
                }
                self.run_command(c);
            }
            RowValue::File(path, line) => {
                let quick_open = self.tools.editor_quick_open;
                self.close_tools();
                if quick_open {
                    self.editor_quick_open(path, line);
                } else {
                    self.reveal_file(path, line);
                }
            }
            RowValue::Content(hit) => {
                self.close_tools();
                self.open_workspace_search_hit(&hit);
            }
            RowValue::Line(_) => {}
            RowValue::BrowseWorkspace => self.open_workspace_picker(),
            RowValue::BrowsePath(path) => self.navigate_path_picker(path),
            RowValue::SelectPath(path) => self.select_workspace_path(path),
            RowValue::SavedSession(root, index) => {
                if root == self.files.root() && !self.write_busy() {
                    self.close_tools();
                    self.apply_saved_terminal_action(
                        root,
                        forge_ui::ContextAction::RestoreTerminal(index),
                    );
                }
            }
            RowValue::Session(id) => {
                let Some(root) = self
                    .terminals
                    .get(id)
                    .and_then(|t| t.workspace_origin())
                    .map(Path::to_path_buf)
                else {
                    if let Some(panel) = &mut self.tools.panel {
                        panel.message = "Session no longer available".into();
                    }
                    return;
                };
                if self.write_busy() || !root.is_dir() {
                    if let Some(panel) = &mut self.tools.panel {
                        panel.message = "Workspace unavailable or a write is in progress".into();
                    }
                    return;
                }
                self.close_tools();
                if root != terminal_sessions::TerminalSessions::root_key(self.files.root()) {
                    self.switch_workspace(root);
                }
                self.activate_terminal_tab(id);
            }
            RowValue::Workspace(path) => {
                if self.write_busy() {
                    if let Some(panel) = &mut self.tools.panel {
                        panel.message = "Wait for the current write to finish".into();
                    }
                } else if !path.is_dir() {
                    if let Some(panel) = &mut self.tools.panel {
                        panel.message =
                            "Directory no longer exists · press O for another path".into();
                    }
                } else {
                    self.close_tools();
                    self.switch_workspace(path);
                }
            }
            RowValue::Git(item) => match kind {
                PanelKind::Git(GitQuery::InteractiveRebase(_)) => {
                    let Some(panel) = &mut self.tools.panel else {
                        return;
                    };
                    let rows = panel.rows.iter().filter_map(|row| match &row.value {
                        RowValue::Git(item) => Some(item),
                        _ => None,
                    });
                    match forge_git::GitPlan::interactive_rebase(rows) {
                        Ok(plan) => {
                            let detail = plan.confirmation().to_owned();
                            self.confirm(
                                Operation::Git(GitAction::Execute(Box::new(plan))),
                                detail,
                                Some(PanelKind::Git(GitQuery::Operations)),
                            );
                        }
                        Err(error) => panel.message = error.to_string(),
                    }
                }
                PanelKind::Git(GitQuery::RemoteBranches) => {
                    self.open_history_child(PanelKind::Git(GitQuery::Integration(item.id)));
                }
                PanelKind::Git(GitQuery::Reflog) => {
                    self.open_history_child(PanelKind::Git(GitQuery::Recover(item.id)));
                }
                PanelKind::Git(
                    GitQuery::Integration(_)
                    | GitQuery::Operations
                    | GitQuery::Recover(_)
                    | GitQuery::UndoCommit,
                ) => {
                    if let Some(plan) = item.plan {
                        let detail = plan.confirmation().to_owned();
                        self.confirm(
                            Operation::Git(GitAction::Execute(plan)),
                            detail,
                            Some(PanelKind::Git(GitQuery::Operations)),
                        );
                    }
                }
                PanelKind::Git(
                    GitQuery::History(_)
                    | GitQuery::HistoryPage { .. }
                    | GitQuery::SearchHistory(_),
                ) => self.open_history_child(PanelKind::Git(GitQuery::Commit(item.id))),
                PanelKind::Git(GitQuery::Commit(oid)) => {
                    if let Some(path) = item.path {
                        self.open_history_child(PanelKind::Git(GitQuery::CommitFile { oid, path }));
                    }
                }
                PanelKind::Git(GitQuery::PublishRemotes(branch)) => {
                    let remote = item.id.clone();
                    self.confirm(
                        Operation::Git(GitAction::PublishBranch {
                            remote: remote.clone(),
                            branch: branch.clone(),
                        }),
                        format!(
                            "Publish local branch {branch} to {remote}/{branch}?\n\nRuns git push --set-upstream {remote} {branch}.\nSets {remote}/{branch} as the tracking branch.\nNo force-push. Remote changes may reject the push."
                        ),
                        Some(PanelKind::Git(GitQuery::Sync)),
                    );
                }
                PanelKind::Git(GitQuery::Branches) => {
                    if item.id == self.scm.branch {
                        if let Some(panel) = &mut self.tools.panel {
                            panel.message = format!("Already on branch {}", item.id);
                        }
                    } else {
                        self.confirm(
                            Operation::Git(GitAction::SwitchBranch(item.id.clone())),
                            format!("Switch this repository to branch {}?", item.id),
                            Some(PanelKind::Git(GitQuery::Branches)),
                        );
                    }
                }
                PanelKind::Git(GitQuery::Stashes) => {
                    // Keep the selected stash list in the navigation stack.
                    // Enter views the patch; Esc returns to this list, not
                    // directly to the Files/Git workspace.
                    self.open_history_child(PanelKind::Git(GitQuery::StashDiff(item.id)))
                }
                PanelKind::Git(GitQuery::Conflicts | GitQuery::ConflictReview(_)) => {
                    if let Some(path) = item.path {
                        if let Some(root) = self.repo_root() {
                            self.close_tools();
                            self.open_conflict_editor(root.join(path));
                        }
                    }
                }
                PanelKind::Git(GitQuery::Worktrees) => {
                    self.close_tools();
                    self.switch_workspace(PathBuf::from(item.id));
                }
                _ => {}
            },
        }
    }

    pub(crate) fn tool_action_key(
        &mut self,
        kind: PanelKind,
        selected: Option<RowValue>,
        key: KeyCode,
    ) {
        if key == KeyCode::Char(':') {
            self.open_history_child(PanelKind::Commands);
            return;
        }
        let kind = match kind {
            PanelKind::Git(query) => {
                if let Some(search) = query.history() {
                    match key {
                        KeyCode::Char('/') => {
                            let input = search.input().to_owned();
                            self.prompt(
                                PromptAction::HistoryFilter(Box::new(search)),
                                "Filter history · empty clears",
                                input,
                                "Message text · author:Alice · sha:abcd · path:\"src/file name.rs\"\nsince:2025-01-01 until:2025-12-31 · combine with spaces",
                            );
                            return;
                        }
                        KeyCode::Char('[' | ']') => {
                            let older = key == KeyCode::Char(']');
                            if self.tools.pending_read.is_some()
                                || (older
                                    && !self
                                        .tools
                                        .panel
                                        .as_ref()
                                        .is_some_and(|p| p.history_has_older))
                            {
                                return;
                            }
                            if let Some(page) = search.page(older) {
                                self.open_tools(PanelKind::Git(page));
                            }
                            return;
                        }
                        _ => PanelKind::Git(GitQuery::History(search.path().map(str::to_owned))),
                    }
                } else {
                    PanelKind::Git(query)
                }
            }
            other => other,
        };
        match (&kind, key) {
            (PanelKind::Git(GitQuery::Branches), KeyCode::Char('R')) => {
                self.open_history_child(PanelKind::Git(GitQuery::RemoteBranches));
                return;
            }
            (PanelKind::Git(GitQuery::Sync), KeyCode::Char('I')) => {
                self.open_history_child(PanelKind::Git(GitQuery::Integration(
                    "@{upstream}".into(),
                )));
                return;
            }
            (PanelKind::Git(GitQuery::Sync | GitQuery::Conflicts), KeyCode::Char('O')) => {
                self.open_history_child(PanelKind::Git(GitQuery::Operations));
                return;
            }
            (PanelKind::Git(GitQuery::Operations), KeyCode::Char('C')) => {
                self.open_history_child(PanelKind::Git(GitQuery::Conflicts));
                return;
            }
            (PanelKind::Git(GitQuery::Branches), KeyCode::Char('A')) => {
                self.prompt(
                    PromptAction::Branch,
                    "Create branch",
                    String::new(),
                    "Creates a branch at HEAD; switch using Enter",
                );
                return;
            }
            (PanelKind::Git(GitQuery::Stashes), KeyCode::Char('A')) => {
                self.prompt(
                    PromptAction::Stash,
                    "Save stash",
                    String::new(),
                    "Stash message · includes untracked files · confirmation follows",
                );
                return;
            }
            (PanelKind::Git(GitQuery::Worktrees), KeyCode::Char('A')) => {
                self.prompt(
                    PromptAction::Worktree,
                    "Create worktree",
                    String::new(),
                    "Path · Git creates a branch named after the directory",
                );
                return;
            }
            (PanelKind::Git(GitQuery::Sync), KeyCode::Char('F')) => {
                self.run_command(Command::Fetch);
                return;
            }
            (PanelKind::Git(GitQuery::Sync), KeyCode::Char('p')) => {
                self.close_tools();
                self.request_pull();
                return;
            }
            (PanelKind::Git(GitQuery::Sync), KeyCode::Char('P')) => {
                let status = self.tools.sync.lines().next().unwrap_or_default().trim();
                if status.starts_with("## No commits yet")
                    || status.starts_with("## Initial commit")
                {
                    if let Some(panel) = &mut self.tools.panel {
                        panel.message =
                            "Create the first commit before publishing this branch".into();
                    }
                    return;
                }
                if self.tools.pending_read.is_some() {
                    if let Some(panel) = &mut self.tools.panel {
                        panel.message =
                            "Checking branch tracking status; retry after loading".into();
                    }
                    return;
                }
                if let Some(branch) = self.unpublished_branch() {
                    self.open_history_child(PanelKind::Git(GitQuery::PublishRemotes(branch)));
                } else {
                    self.close_tools();
                    self.request_push();
                }
                return;
            }
            _ => {}
        }
        let Some(selected) = selected else {
            return;
        };
        if let (PanelKind::Lines(diff), RowValue::Line(index)) = (&kind, &selected) {
            let stage = diff.side == DiffSide::Unstaged;
            if key == KeyCode::Char(if stage { 's' } else { 'u' }) {
                self.start_tool_operation(
                    Operation::Line {
                        diff: diff.clone(),
                        index: *index,
                    },
                    None,
                );
            }
            return;
        }
        let RowValue::Git(item) = selected else {
            return;
        };
        let after = Some(kind.clone());
        match (kind, key) {
            (PanelKind::Git(GitQuery::History(None)), KeyCode::Char('I')) => {
                self.open_history_child(PanelKind::Git(GitQuery::InteractiveRebase(item.id)))
            }
            (PanelKind::Git(GitQuery::InteractiveRebase(_)), KeyCode::Char(ch)) => {
                let Some(panel) = &mut self.tools.panel else {
                    return;
                };
                let i = panel.selected;
                let Some(row) = panel.rows.get_mut(i) else {
                    return;
                };
                let verb = match ch {
                    'J' | 'K' => {
                        let next = i.saturating_add_signed(if ch == 'J' { 1 } else { -1 });
                        if next < panel.rows.len() {
                            panel.rows.swap(i, next);
                            panel.select_row(next);
                            panel.message.clear();
                        }
                        return;
                    }
                    'p' => "pick",
                    's' => "squash",
                    'f' => "fixup",
                    'd' => "drop",
                    _ => return,
                };
                if let RowValue::Git(item) = &mut row.value {
                    if item.set_rebase_action(verb) {
                        row.label.clone_from(&item.label);
                        panel.message.clear();
                    }
                }
            }
            (PanelKind::Git(GitQuery::History(_)), KeyCode::Char(' ')) => {
                self.tools.pinned = Some(item.clone());
                if let Some(p) = &mut self.tools.panel {
                    p.message = format!("Pinned {} · select second version, then D", item.label);
                }
            }
            (PanelKind::Git(GitQuery::History(path)), KeyCode::Char('D')) => {
                if let Some(old) = self.tools.pinned.clone() {
                    self.open_history_child(PanelKind::Git(GitQuery::Compare {
                        old: old.id,
                        new: item.id,
                        old_path: if path.is_some() { old.path } else { None },
                        new_path: if path.is_some() { item.path } else { None },
                    }));
                } else if let Some(p) = &mut self.tools.panel {
                    p.message = "Pin the first version with Space".into();
                }
            }
            (PanelKind::Git(GitQuery::History(_)), KeyCode::Char('C')) => self.confirm(
                Operation::Git(GitAction::CherryPick(item.id.clone())),
                format!(
                    "Cherry-pick {} into this branch? Conflicts may require resolution.",
                    item.label
                ),
                after,
            ),
            (PanelKind::Git(GitQuery::History(_)), KeyCode::Char('R')) => self.confirm(
                Operation::Git(GitAction::Revert(item.id.clone())),
                format!("Create a commit reverting {}?", item.label),
                after,
            ),
            (PanelKind::Git(GitQuery::Branches), KeyCode::Char('I')) => {
                self.open_history_child(PanelKind::Git(GitQuery::Integration(format!(
                    "refs/heads/{}",
                    item.id
                ))))
            }
            (PanelKind::Git(GitQuery::Branches), KeyCode::Char('r')) => self.prompt(
                PromptAction::RenameBranch(item.id.clone()),
                "Rename branch",
                item.id,
                "New branch name",
            ),
            (PanelKind::Git(GitQuery::Branches), KeyCode::Char('X')) => self.confirm(
                Operation::Git(GitAction::DeleteBranch(item.id.clone())),
                format!(
                    "Delete branch {}? Git refuses unmerged or checked-out branches.",
                    item.id
                ),
                after,
            ),
            (PanelKind::Git(GitQuery::Branches), KeyCode::Char('D')) => {
                self.open_history_child(PanelKind::Git(GitQuery::BranchDiff(item.id)))
            }
            (PanelKind::Git(GitQuery::Stashes), KeyCode::Char('a')) => self.confirm(
                Operation::Git(GitAction::ApplyStash(item.id.clone())),
                format!("Apply {}? The stash is kept.", item.label),
                after,
            ),
            (PanelKind::Git(GitQuery::Stashes), KeyCode::Char('I')) => self.confirm(
                Operation::Git(GitAction::ApplyStashIndexed(item.id.clone())),
                format!("Apply {} and restore the original staged/index state? Stash is kept. Git may reject index conflicts.", item.label),
                after.clone(),
            ),
            (PanelKind::Git(GitQuery::Stashes), KeyCode::Char('p')) => self.confirm(
                Operation::Git(GitAction::PopStash(item.id.clone())),
                format!("Pop {}? Applies changes and permanently removes this stash on success. On conflicts the stash is retained.", item.label),
                after.clone(),
            ),
            (PanelKind::Git(GitQuery::Stashes), KeyCode::Char('X')) => self.confirm(
                Operation::Git(GitAction::DropStash(item.id.clone())),
                format!("Permanently drop {}?", item.label),
                after,
            ),
            (PanelKind::Git(GitQuery::Conflicts), KeyCode::Char('V')) => {
                self.open_history_child(PanelKind::Git(GitQuery::ConflictReview(item.id)));
            }
            (PanelKind::Git(GitQuery::Conflicts), KeyCode::Char('o') | KeyCode::Char('t')) => self
                .confirm(
                    Operation::Git(GitAction::Resolve {
                        paths: vec![item.id.clone()],
                        ours: key == KeyCode::Char('o'),
                    }),
                    format!(
                        "Replace {} with {} and stage the resolution?",
                        item.id,
                        if key == KeyCode::Char('o') {
                            "ours"
                        } else {
                            "theirs"
                        }
                    ),
                    after,
                ),
            (PanelKind::Git(GitQuery::Conflicts), KeyCode::Char('s')) => self.confirm(
                Operation::Git(GitAction::MarkResolved(vec![item.id.clone()])),
                format!(
                    "Stage {} as resolved? Verify manual edits and remove conflict markers first.",
                    item.id
                ),
                after,
            ),
            (PanelKind::Git(GitQuery::Conflicts), KeyCode::Char('e')) => {
                if let Some(root) = self.repo_root() {
                    self.close_tools();
                    self.open_conflict_editor(root.join(item.id));
                }
            }
            (PanelKind::Git(GitQuery::Worktrees), KeyCode::Char('X')) => {
                let path = PathBuf::from(&item.id);
                if self.files.root().starts_with(&path) {
                    if let Some(p) = &mut self.tools.panel {
                        p.message = "Switch away before removing the current worktree".into();
                    }
                } else {
                    self.confirm(
                        Operation::Git(GitAction::RemoveWorktree(path)),
                        format!(
                            "Remove worktree {}? Git refuses dirty or locked worktrees.",
                            item.id
                        ),
                        after,
                    );
                }
            }
            _ => {}
        }
    }
}
