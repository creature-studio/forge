use super::*;
use std::path::PathBuf;
mod history;
mod workflow;
pub use history::HistorySearch;
pub use workflow::GitPlan;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug)]
pub enum GitQuery {
    History(Option<String>),
    SearchHistory(Box<HistorySearch>),
    HistoryPage {
        path: Option<String>,
        skip: usize,
    },
    Commit(String),
    CommitFile {
        oid: String,
        path: String,
    },
    Compare {
        old: String,
        new: String,
        old_path: Option<String>,
        new_path: Option<String>,
    },
    Branches,
    RemoteBranches,
    Integration(String),
    InteractiveRebase(String),
    Operations,
    Reflog,
    Recover(String),
    UndoCommit,
    Summary(String),
    BranchDiff(String),
    Stashes,
    StashDiff(String),
    Conflicts,
    ConflictReview(String),
    Worktrees,
    Sync,
    /// Select the remote for publishing a local branch that has no upstream.
    PublishRemotes(String),
}

#[derive(Clone, Debug)]
pub struct GitItem {
    pub plan: Option<Box<GitPlan>>,
    pub id: String,
    pub label: String,
    /// Historical path for a file revision, otherwise an affected file/worktree path.
    pub path: Option<String>,
}

#[derive(Clone, Debug)]
pub enum GitAction {
    Execute(Box<GitPlan>),
    CreateBranch(String),
    SwitchBranch(String),
    RenameBranch {
        old: String,
        new: String,
    },
    DeleteBranch(String),
    PublishBranch {
        remote: String,
        branch: String,
    },
    SaveStash(String),
    /// Stash only worktree changes; retain staged/index content.
    SaveStashUnstaged(String),
    ApplyStash(String),
    /// Like Apply, but restore the original staged/index state.
    ApplyStashIndexed(String),
    /// Git stash pop: apply and drop only when apply succeeds.
    PopStash(String),
    DropStash(String),
    Resolve {
        paths: Vec<String>,
        ours: bool,
    },
    MarkResolved(Vec<String>),
    Amend(String),
    CherryPick(String),
    Revert(String),
    Fetch,
    AddWorktree(PathBuf),
    RemoveWorktree(PathBuf),
    Discard(Vec<String>),
    RevertWorktree {
        tracked: Vec<String>,
        untracked: Vec<String>,
    },
    RevertStaged(Vec<String>),
    AbortMerge,
    AbortCherryPick,
    AbortRevert,
    ContinueCherryPick,
    ContinueRevert,
}

#[derive(Debug)]
struct RevertStatus {
    index: u8,
    worktree: u8,
    path: String,
    original: Option<String>,
}

fn revert_error(message: impl Into<String>) -> GitWriteError {
    GitWriteError::Command {
        op: "revert changes",
        code: -1,
        stderr: message.into(),
    }
}

async fn revert_status(repo: &Path) -> Result<Vec<RevertStatus>, GitWriteError> {
    let output = run_git(
        repo,
        "status",
        strings(&[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--renames",
        ]),
    )
    .await?;
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| revert_error("Non-UTF-8 Git paths cannot be safely reverted"))?;
    let mut fields = text.split_terminator('\0');
    let mut result = Vec::new();
    while let Some(field) = fields.next() {
        let b = field.as_bytes();
        if b.len() < 4 || b[2] != b' ' {
            return Err(revert_error("Unexpected Git status; refresh and retry"));
        }
        let original = if matches!(b[0], b'R' | b'C') || matches!(b[1], b'R' | b'C') {
            Some(
                fields
                    .next()
                    .ok_or_else(|| revert_error("Missing rename source"))?
                    .to_owned(),
            )
        } else {
            None
        };
        result.push(RevertStatus {
            index: b[0],
            worktree: b[1],
            path: field[3..].to_owned(),
            original,
        });
    }
    Ok(result)
}

fn overlaps(a: &str, b: &str) -> bool {
    Path::new(a).starts_with(Path::new(b)) || Path::new(b).starts_with(Path::new(a))
}

fn conflicted(s: &RevertStatus) -> bool {
    s.index == b'U'
        || s.worktree == b'U'
        || matches!((s.index, s.worktree), (b'A', b'A') | (b'D', b'D'))
}

async fn revert_worktree(
    repo: &Path,
    tracked: Vec<String>,
    untracked: Vec<String>,
) -> Result<String, GitWriteError> {
    if tracked.is_empty() && untracked.is_empty() {
        return Err(GitWriteError::NoPaths);
    }
    let status = revert_status(repo).await?;
    for path in &untracked {
        if !status
            .iter()
            .any(|s| s.path == *path && s.index == b'?' && s.worktree == b'?')
        {
            return Err(revert_error(format!(
                "New file status changed: {path}. Refresh and retry."
            )));
        }
    }
    for path in &tracked {
        if !status
            .iter()
            .any(|s| s.path == *path && !conflicted(s) && matches!(s.worktree, b'M' | b'D' | b'T'))
        {
            return Err(revert_error(format!(
                "Tracked file status changed: {path}. Refresh and retry."
            )));
        }
    }
    if !tracked.is_empty() {
        let mut args = strings(&["--literal-pathspecs", "restore", "--worktree", "--"]);
        args.extend(tracked.iter().cloned());
        run_git(repo, "restore", args).await?;
    }
    if !untracked.is_empty() {
        // Exact paths only; no -d, -x, double force or repository-wide clean.
        let mut args = strings(&["--literal-pathspecs", "clean", "-f", "--"]);
        args.extend(untracked.iter().cloned());
        run_git(repo, "clean", args).await?;
        if untracked
            .iter()
            .any(|p| repo.join(p).symlink_metadata().is_ok())
        {
            return Err(revert_error(
                "Some new files could not be removed; refresh Git status",
            ));
        }
    }
    Ok(format!(
        "Reverted {} tracked and {} new file(s); staged changes kept",
        tracked.len(),
        untracked.len()
    ))
}

async fn revert_staged(repo: &Path, paths: Vec<String>) -> Result<String, GitWriteError> {
    if paths.is_empty() {
        return Err(GitWriteError::NoPaths);
    }
    let status = revert_status(repo).await?;
    let mut restore = Vec::new();
    for path in &paths {
        let row = status
            .iter()
            .find(|s| {
                (s.path == *path || s.original.as_deref() == Some(path.as_str()))
                    && matches!(s.index, b'A' | b'M' | b'D' | b'R' | b'T')
            })
            .ok_or_else(|| {
                revert_error(format!("Staged status changed: {path}. Refresh and retry."))
            })?;
        if conflicted(row) || row.worktree != b' ' {
            return Err(revert_error(format!(
                "Additional unstaged edits in {path}; revert those separately first."
            )));
        }
        restore.push(row.path.clone());
        if let Some(original) = &row.original {
            restore.push(original.clone());
        }
    }
    restore.sort();
    restore.dedup();
    for row in &status {
        if row.worktree != b' '
            && restore.iter().any(|p| {
                overlaps(p, &row.path) || row.original.as_ref().is_some_and(|old| overlaps(p, old))
            })
        {
            return Err(revert_error(format!(
                "Unstaged changes overlap {}; nothing reverted.",
                row.path
            )));
        }
    }
    let mut args = strings(&[
        "--literal-pathspecs",
        "restore",
        "--source=HEAD",
        "--staged",
        "--worktree",
        "--",
    ]);
    args.extend(restore);
    run_git(repo, "restore", args).await?;
    Ok(format!("Reverted {} staged file(s) to HEAD", paths.len()))
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|x| (*x).to_owned()).collect()
}

/// Exact paths and line counts from Git's NUL-delimited numstat protocol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitFileStat {
    pub path: String,
    pub additions: usize,
    pub deletions: usize,
    pub binary: bool,
}

fn parse_commit_numstat(text: &str) -> Vec<CommitFileStat> {
    let mut records = text.split('\0');
    let mut files = Vec::new();
    while let Some(record) = records.next().filter(|r| !r.is_empty()) {
        let mut fields = record.splitn(3, '\t');
        let (Some(added), Some(deleted), Some(path)) =
            (fields.next(), fields.next(), fields.next())
        else {
            break;
        };
        // With -z, renames use an empty path followed by old and new records.
        let path = if path.is_empty() {
            let (Some(_old), Some(new)) = (records.next(), records.next()) else {
                break;
            };
            new
        } else {
            path
        };
        files.push(CommitFileStat {
            path: path.into(),
            additions: added.parse().unwrap_or(0),
            deletions: deleted.parse().unwrap_or(0),
            binary: added == "-" || deleted == "-",
        });
    }
    files
}

impl CliWriteBackend {
    /// Metadata and exact changed-file identities, relative to the first parent
    /// (the same comparison used by the history tree and per-file diff).
    pub async fn commit_detail(
        &self,
        repo: &Path,
        oid: &str,
    ) -> Result<(String, Vec<CommitFileStat>), GitWriteError> {
        let metadata = self
            .text(
                repo,
                strings(&[
                    "show",
                    "--no-patch",
                    "--no-color",
                    "--format=fuller",
                    oid,
                    "--",
                ]),
            )
            .await?;
        let stats = self
            .text(
                repo,
                strings(&[
                    "show",
                    "--format=",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-color",
                    "--numstat",
                    "-z",
                    "--first-parent",
                    "--diff-merges=first-parent",
                    "-M",
                    oid,
                    "--",
                ]),
            )
            .await?;
        Ok((metadata, parse_commit_numstat(&stats)))
    }

    /// Unified diff of one file as changed by `oid` (read-only, for history).
    ///
    /// `-m --first-parent` matches [`gix`'s first-parent tree diff] used to list
    /// a commit's files: plain `git show` prints a combined diff for merges,
    /// which is empty when the merge simply takes one side.
    pub async fn commit_file_diff(
        &self,
        repo: &Path,
        oid: &str,
        path: &str,
    ) -> Result<FileDiff, GitWriteError> {
        let text = self
            .text(
                repo,
                strings(&[
                    "--literal-pathspecs",
                    "show",
                    "-m",
                    "--first-parent",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-color",
                    "--format=",
                    oid,
                    "--",
                    path,
                ]),
            )
            .await?;
        Ok(FileDiff {
            repo_root: repo.to_path_buf(),
            path: path.to_string(),
            side: DiffSide::Unstaged,
            full_new_lines: git_blob_lines(repo, &format!("{oid}:{path}")).await,
            lines: parse_unified_diff(&text),
        })
    }

    pub async fn apply_line(
        &self,
        repo: &Path,
        diff: &FileDiff,
        index: usize,
    ) -> Result<(), GitWriteError> {
        let hunk = diff
            .hunks()
            .into_iter()
            .find(|h| index > h.start && index < h.end)
            .ok_or(GitWriteError::NoHunk)?;
        self.apply_selection(repo, diff, &hunk, &[index], false)
            .await
    }

    /// Apply a selection in one transaction. Discard targets the worktree;
    /// stage/unstage targets only the index.
    pub async fn apply_selection(
        &self,
        repo: &Path,
        diff: &FileDiff,
        hunk: &DiffHunk,
        indices: &[usize],
        discard: bool,
    ) -> Result<(), GitWriteError> {
        if discard && diff.side != DiffSide::Unstaged {
            return Err(GitWriteError::NoHunk);
        }
        self.validate_reviewed_hunk(repo, diff, hunk).await?;
        let patch = diff
            .range_patch(hunk, indices, discard || diff.side == DiffSide::Staged)
            .ok_or(GitWriteError::EmptyPatch)?;
        if discard {
            self.apply_worktree_patch(repo, &patch, false).await
        } else {
            self.apply_cached_patch(repo, &patch, false).await
        }
    }
    async fn text(&self, repo: &Path, args: Vec<String>) -> Result<String, GitWriteError> {
        // Queries only read Git state; prevent optional index refresh locks
        // from competing with user-initiated write operations.
        let mut read_args = vec!["--no-optional-locks".into()];
        read_args.extend(args);
        let out = run_git(repo, "workbench", read_args).await?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Structured list payloads use NUL delimiters; paths never become shell code.
    pub async fn query(
        &self,
        repo: &Path,
        query: GitQuery,
    ) -> Result<(Vec<GitItem>, String), GitWriteError> {
        let mut items = Vec::new();
        let detail;
        match query {
            GitQuery::History(_) | GitQuery::HistoryPage { .. } | GitQuery::SearchHistory(_) => {
                let search = query.history().expect("history query");
                let (rows, older) = self.history_page(repo, &search).await?;
                detail = search.description(rows.len(), older);
                items = rows;
            }
            GitQuery::Commit(oid) => {
                detail = self
                    .text(
                        repo,
                        strings(&[
                            "-c",
                            "core.quotePath=false",
                            "show",
                            "--no-ext-diff",
                            "--no-textconv",
                            "--no-color",
                            "--stat",
                            "--format=fuller",
                            &oid,
                            "--",
                        ]),
                    )
                    .await?;
                let files = self
                    .text(
                        repo,
                        strings(&[
                            "diff-tree",
                            "--root",
                            "--no-commit-id",
                            "--name-only",
                            "-r",
                            "-z",
                            &oid,
                            "--",
                        ]),
                    )
                    .await?;
                for path in files.split('\0').filter(|p| !p.is_empty()) {
                    items.push(GitItem {
                        plan: None,
                        id: oid.clone(),
                        label: path.into(),
                        path: Some(path.into()),
                    });
                }
            }
            GitQuery::CommitFile { oid, path } => {
                detail = self
                    .text(
                        repo,
                        strings(&[
                            "--literal-pathspecs",
                            "show",
                            "--no-ext-diff",
                            "--no-textconv",
                            "--no-color",
                            &oid,
                            "--",
                            &path,
                        ]),
                    )
                    .await?;
            }
            GitQuery::Compare {
                old,
                new,
                old_path,
                new_path,
            } => {
                let old = self
                    .text(
                        repo,
                        strings(&[
                            "rev-parse",
                            "--verify",
                            "--end-of-options",
                            &format!("{old}^{{commit}}"),
                        ]),
                    )
                    .await?
                    .trim()
                    .to_owned();
                let new = self
                    .text(
                        repo,
                        strings(&[
                            "rev-parse",
                            "--verify",
                            "--end-of-options",
                            &format!("{new}^{{commit}}"),
                        ]),
                    )
                    .await?
                    .trim()
                    .to_owned();
                let a = old_path
                    .as_ref()
                    .map_or(old.clone(), |p| format!("{old}:{p}"));
                let b = new_path
                    .as_ref()
                    .map_or(new.clone(), |p| format!("{new}:{p}"));
                let missing = if old_path.is_some() && new_path.is_some() {
                    !run_git_raw(repo, "cat-file", strings(&["cat-file", "-e", &a]))
                        .await?
                        .status
                        .success()
                        || !run_git_raw(repo, "cat-file", strings(&["cat-file", "-e", &b]))
                            .await?
                            .status
                            .success()
                } else {
                    false
                };
                let mut args = strings(&[
                    "--literal-pathspecs",
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-color",
                ]);
                if missing {
                    // A deletion revision has no file blob. Compare the two trees at
                    // the historical paths so additions/deletions remain reviewable.
                    args.extend([old, new, "--".into()]);
                    args.extend(old_path);
                    args.extend(new_path);
                } else {
                    args.extend([a, b, "--".into()]);
                }
                detail = self.text(repo, args).await?;
            }
            GitQuery::RemoteBranches => return self.remote_branches(repo).await,
            GitQuery::Integration(target) => return self.integration(repo, &target).await,
            GitQuery::InteractiveRebase(first) => return self.rebase_series(repo, &first).await,
            GitQuery::Operations => return self.operations(repo).await,
            GitQuery::Reflog => return self.reflog(repo).await,
            GitQuery::Recover(oid) => return self.recovery(repo, Some(oid)).await,
            GitQuery::UndoCommit => return self.recovery(repo, None).await,
            GitQuery::Summary(path) => return self.change_summary(repo, &path).await,
            GitQuery::Branches => {
                let text = self.text(repo, strings(&["for-each-ref", "--format=%(refname:lstrip=2)%00%(HEAD) %(refname:lstrip=2)  %(upstream:track)  %(subject)", "refs/heads/"])).await?;
                for line in text.lines() {
                    if let Some((id, label)) = line.split_once('\0') {
                        items.push(GitItem {
                            plan: None,
                            id: id.into(),
                            label: label.into(),
                            path: None,
                        });
                    }
                }
                detail = "I compare / merge / rebase · R remote branches · D diff against HEAD\nEnter switch · A create · r rename · X delete (merged only)".into();
            }
            GitQuery::BranchDiff(branch) => {
                detail = self
                    .text(
                        repo,
                        strings(&[
                            "diff",
                            "--no-ext-diff",
                            "--no-textconv",
                            "--no-color",
                            "HEAD",
                            &branch,
                            "--",
                        ]),
                    )
                    .await?;
            }
            GitQuery::Stashes => {
                let text = self
                    .text(repo, strings(&["stash", "list", "--format=%H%x00%gd  %gs"]))
                    .await?;
                for line in text.lines() {
                    if let Some((id, label)) = line.split_once('\0') {
                        items.push(GitItem {
                            plan: None,
                            id: id.into(),
                            label: label.into(),
                            path: None,
                        });
                    }
                }
                detail = "Enter view diff · A save with untracked files · a apply (keeps stash) · X drop".into();
            }
            GitQuery::StashDiff(id) => {
                detail = self
                    .text(
                        repo,
                        strings(&[
                            "stash",
                            "show",
                            "--no-ext-diff",
                            "--no-textconv",
                            "--no-color",
                            "--include-untracked",
                            "-p",
                            &id,
                        ]),
                    )
                    .await?;
            }
            GitQuery::ConflictReview(path) => return self.conflict_review(repo, path).await,
            GitQuery::Conflicts => {
                let text = self
                    .text(
                        repo,
                        strings(&["diff", "--name-only", "--diff-filter=U", "-z"]),
                    )
                    .await?;
                for path in text.split('\0').filter(|p| !p.is_empty()) {
                    items.push(GitItem {
                        plan: None,
                        id: path.into(),
                        label: path.into(),
                        path: Some(path.into()),
                    });
                }
                detail = "V three-way review · Enter edit · e $EDITOR · o use ours · t use theirs · s mark resolved (stage) · O Git operations".into();
            }
            GitQuery::Worktrees => {
                let text = self
                    .text(repo, strings(&["worktree", "list", "--porcelain", "-z"]))
                    .await?;
                let mut current: Option<GitItem> = None;
                for field in text.split('\0') {
                    if let Some(path) = field.strip_prefix("worktree ") {
                        if let Some(item) = current.take() {
                            items.push(item);
                        }
                        current = Some(GitItem {
                            plan: None,
                            id: path.into(),
                            label: path.into(),
                            path: Some(path.into()),
                        });
                    } else if let Some(item) = &mut current {
                        if let Some(branch) = field.strip_prefix("branch ") {
                            item.label.push_str(&format!(
                                "  {}",
                                branch.trim_start_matches("refs/heads/")
                            ));
                        }
                    }
                }
                if let Some(item) = current {
                    items.push(item);
                }
                detail =
                    "Enter switch workspace · A create worktree · X remove clean worktree".into();
            }
            GitQuery::PublishRemotes(branch) => {
                let remotes = self.text(repo, strings(&["remote"])).await?;
                items.extend(
                    remotes
                        .lines()
                        .filter(|r| !r.trim().is_empty())
                        .map(|remote| GitItem {
                            plan: None,
                            id: remote.to_owned(),
                            label: format!("Remote: {remote}"),
                            path: None,
                        }),
                );
                detail = if items.is_empty() {
                    format!("No remotes configured for {branch}. Add a remote first using git remote add <name> <url>; no push was attempted.")
                } else {
                    format!("Publish local branch {branch} (currently without upstream).\nChoose a remote and press Enter, then confirm.\nThis runs git push --set-upstream and sets the tracking branch. No force-push.")
                };
            }
            GitQuery::Sync => {
                let status = self
                    .text(repo, strings(&["status", "--short", "--branch"]))
                    .await?;
                let fetch = self
                    .text(repo, strings(&["rev-parse", "--git-path", "FETCH_HEAD"]))
                    .await?;
                let fetch_path = PathBuf::from(fetch.trim());
                let fetch_path = if fetch_path.is_absolute() {
                    fetch_path
                } else {
                    repo.join(fetch_path)
                };
                let last = std::fs::metadata(&fetch_path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .map(|d| format!("{} seconds ago", d.as_secs()))
                    .unwrap_or_else(|| "never".into());
                let untracked = status.lines().next().unwrap_or_default();
                let publish = untracked.starts_with("## ")
                    && !untracked.contains("...")
                    && !untracked.contains("No commits yet")
                    && !untracked.contains("Initial commit");
                let operation = workflow::progress(fetch_path.parent().unwrap_or(repo))?
                    .map(|step| format!("{} in progress · O continue / abort\n", step.command))
                    .unwrap_or_default();
                detail = format!("{status}\n{operation}Last FETCH_HEAD update: {last}\n\nF fetch · p pull --ff-only · {}\nI compare upstream · O Git operations\nRemote errors remain visible here and in the footer.",
                    if publish { "P Publish Branch (choose remote, confirm)" }
                    else { "P push" });
            }
        }
        Ok((items, detail))
    }

    pub async fn action(&self, repo: &Path, action: GitAction) -> Result<String, GitWriteError> {
        let action = match action {
            GitAction::Discard(tracked) => {
                return revert_worktree(repo, tracked, Vec::new()).await;
            }
            GitAction::RevertWorktree { tracked, untracked } => {
                return revert_worktree(repo, tracked, untracked).await;
            }
            GitAction::RevertStaged(paths) => {
                return revert_staged(repo, paths).await;
            }
            other => other,
        };
        let summary = match &action {
            GitAction::Execute(plan) => return self.execute_plan(repo, plan).await,
            GitAction::CreateBranch(name) => format!("Created branch {name}"),
            GitAction::SwitchBranch(name) => format!("Switched to branch {name}"),
            GitAction::RenameBranch { old, new } => format!("Renamed branch {old} to {new}"),
            GitAction::DeleteBranch(name) => format!("Deleted branch {name}"),
            GitAction::PublishBranch { remote, branch } => {
                format!("Published {branch} to {remote} and set upstream")
            }
            GitAction::SaveStash(_) => "Saved tracked and untracked changes to stash".into(),
            GitAction::SaveStashUnstaged(_) => {
                "Stashed unstaged changes; staged changes kept".into()
            }
            GitAction::ApplyStash(_) => "Applied stash; saved stash kept".into(),
            GitAction::ApplyStashIndexed(_) => {
                "Applied stash with original staged state; saved stash kept".into()
            }
            GitAction::PopStash(_) => "Popped stash; entry removed after successful apply".into(),
            GitAction::DropStash(_) => "Deleted stash".into(),
            GitAction::Resolve { paths, ours } => format!(
                "Resolved and staged {} files using {}",
                paths.len(),
                if *ours { "ours" } else { "theirs" }
            ),
            GitAction::MarkResolved(paths) => format!("Staged {} resolved files", paths.len()),
            GitAction::Amend(_) => "Amended latest commit with staged changes".into(),
            GitAction::CherryPick(id) => format!("Cherry-picked {id}"),
            GitAction::Revert(id) => format!("Created revert commit for {id}"),
            GitAction::Fetch => "Fetched all remotes".into(),
            GitAction::AddWorktree(path) => format!("Created worktree {}", path.display()),
            GitAction::RemoveWorktree(path) => format!("Removed worktree {}", path.display()),
            GitAction::RevertWorktree { .. } | GitAction::RevertStaged(_) => unreachable!(),
            GitAction::Discard(paths) => format!(
                "Discarded worktree changes in {} files; staged changes kept",
                paths.len()
            ),
            GitAction::AbortMerge => "Aborted merge".into(),
            GitAction::AbortCherryPick => "Aborted cherry-pick".into(),
            GitAction::AbortRevert => "Aborted revert".into(),
            GitAction::ContinueCherryPick => "Continued cherry-pick".into(),
            GitAction::ContinueRevert => "Continued revert".into(),
        };
        let is_stash_pop = matches!(&action, GitAction::PopStash(_));
        let mut args;
        match action {
            GitAction::Execute(_) => unreachable!(),
            GitAction::CreateBranch(name) => {
                self.text(repo, strings(&["check-ref-format", "--branch", &name]))
                    .await?;
                args = strings(&["branch", "--", &name]);
            }
            GitAction::SwitchBranch(name) => args = strings(&["switch", "--", &name]),
            GitAction::RenameBranch { old, new } => {
                self.text(repo, strings(&["check-ref-format", "--branch", &new]))
                    .await?;
                args = strings(&["branch", "-m", "--", &old, &new]);
            }
            GitAction::DeleteBranch(name) => args = strings(&["branch", "-d", "--", &name]),
            GitAction::PublishBranch { remote, branch } => {
                // Recheck at execution time: picker state can become stale if
                // a different terminal switches branch or configures upstream.
                let current = self
                    .text(
                        repo,
                        strings(&["symbolic-ref", "--quiet", "--short", "HEAD"]),
                    )
                    .await?;
                if current.trim() != branch {
                    return Err(GitWriteError::Command {
                        op: "publish",
                        code: -1,
                        stderr: format!("Current branch changed to {}; expected {branch}. Reopen Publish Branch.", current.trim()),
                    });
                }
                let head =
                    run_git_raw(repo, "publish", strings(&["rev-parse", "--verify", "HEAD"]))
                        .await?;
                if !head.status.success() {
                    return Err(GitWriteError::Command {
                        op: "publish",
                        code: -1,
                        stderr: format!("Cannot publish branch {branch}: no commits yet. Create a commit first (HEAD is not available)."),
                    });
                }
                let existing_upstream = run_git_raw(
                    repo,
                    "publish",
                    strings(&[
                        "rev-parse",
                        "--abbrev-ref",
                        "--symbolic-full-name",
                        "@{upstream}",
                    ]),
                )
                .await?;
                // A configured upstream may be "gone": @{upstream} cannot
                // resolve its remote-tracking ref, yet changing tracking
                // silently would still be wrong. Inspect branch config too.
                let configured_remote = run_git_raw(
                    repo,
                    "publish",
                    vec![
                        "config".into(),
                        "--get".into(),
                        format!("branch.{branch}.remote"),
                    ],
                )
                .await?;
                if configured_remote.status.success() {
                    return Err(GitWriteError::Command {
                        op: "publish",
                        code: -1,
                        stderr: format!("Branch {branch} already has a configured upstream remote. Use normal Push, or explicitly change tracking configuration."),
                    });
                }
                if existing_upstream.status.success() {
                    return Err(GitWriteError::Command {
                        op: "publish",
                        code: -1,
                        stderr: format!(
                            "Branch {branch} already tracks {}. Use normal Push.",
                            String::from_utf8_lossy(&existing_upstream.stdout).trim()
                        ),
                    });
                }
                let remotes = self.text(repo, strings(&["remote"])).await?;
                if !remotes.lines().any(|r| r == remote) {
                    return Err(GitWriteError::Command {
                        op: "publish",
                        code: -1,
                        stderr: format!(
                            "Remote {remote} is not configured. Refresh the remote list."
                        ),
                    });
                }
                // Explicit fully-qualified source/destination, no shell and no
                // force flag. '--' prevents remote names resembling options.
                args = vec![
                    "push".into(),
                    "--set-upstream".into(),
                    "--".into(),
                    remote,
                    format!("refs/heads/{branch}:refs/heads/{branch}"),
                ];
            }
            GitAction::SaveStash(message) => {
                args = strings(&["stash", "push", "--include-untracked", "-m", &message])
            }
            GitAction::SaveStashUnstaged(message) => {
                args = strings(&[
                    "stash",
                    "push",
                    "--keep-index",
                    "--include-untracked",
                    "-m",
                    &message,
                ])
            }
            GitAction::ApplyStash(id) => args = strings(&["stash", "apply", &id]),
            GitAction::ApplyStashIndexed(id) => args = strings(&["stash", "apply", "--index", &id]),
            GitAction::PopStash(id) | GitAction::DropStash(id) => {
                // Resolve the pinned object back to its current reflog entry. Never drop a shifted index.
                let text = self
                    .text(repo, strings(&["stash", "list", "--format=%H%x00%gd"]))
                    .await?;
                let reference = text
                    .lines()
                    .find_map(|l| {
                        l.split_once('\0')
                            .filter(|(hash, _)| *hash == id)
                            .map(|(_, r)| r.to_owned())
                    })
                    .ok_or(GitWriteError::NoPaths)?;
                args = if is_stash_pop {
                    // Git itself leaves the stash in the reflog if applying
                    // it fails or conflicts. The pinned object is resolved
                    // to the current reflog ref just before execution.
                    strings(&["stash", "pop", &reference])
                } else {
                    strings(&["stash", "drop", &reference])
                };
            }
            GitAction::Resolve { paths, ours } => {
                args = strings(&[
                    "--literal-pathspecs",
                    "checkout",
                    if ours { "--ours" } else { "--theirs" },
                    "--",
                ]);
                args.extend(paths.clone());
                self.text(repo, args).await?;
                args = strings(&["--literal-pathspecs", "add", "--"]);
                args.extend(paths);
            }
            GitAction::MarkResolved(paths) => {
                args = strings(&["--literal-pathspecs", "add", "--"]);
                args.extend(paths);
            }
            GitAction::Amend(message) => {
                if message.trim().is_empty() {
                    return Err(GitWriteError::EmptyMessage);
                }
                args = strings(&["commit", "--amend", "-m", &message]);
            }
            GitAction::CherryPick(id) => args = strings(&["cherry-pick", &id]),
            GitAction::Revert(id) => args = strings(&["revert", "--no-edit", &id]),
            GitAction::Fetch => args = strings(&["fetch", "--all", "--prune"]),
            GitAction::AddWorktree(path) => {
                args = vec![
                    "worktree".into(),
                    "add".into(),
                    "--".into(),
                    path.to_string_lossy().into(),
                ]
            }
            GitAction::RemoveWorktree(path) => {
                args = vec![
                    "worktree".into(),
                    "remove".into(),
                    "--".into(),
                    path.to_string_lossy().into(),
                ]
            }
            GitAction::RevertWorktree { .. } | GitAction::RevertStaged(_) => unreachable!(),
            GitAction::Discard(paths) => {
                path_args(&paths.iter().map(Path::new).collect::<Vec<_>>())?;
                args = strings(&["--literal-pathspecs", "restore", "--worktree", "--"]);
                args.extend(paths);
            }
            GitAction::AbortMerge => args = strings(&["merge", "--abort"]),
            GitAction::AbortCherryPick => args = strings(&["cherry-pick", "--abort"]),
            GitAction::AbortRevert => args = strings(&["revert", "--abort"]),
            GitAction::ContinueCherryPick => args = strings(&["cherry-pick", "--continue"]),
            GitAction::ContinueRevert => args = strings(&["revert", "--continue"]),
        }
        let output = run_git_raw(repo, "workbench", args).await?;
        if output.status.success() {
            Ok(summary)
        } else {
            summarize_remote(output, "operation")
        }
    }

    /// Apply an explicitly reviewed patch to the worktree; the index is preserved.
    pub async fn discard_hunk(
        &self,
        repo: &Path,
        diff: &FileDiff,
        hunk: &DiffHunk,
    ) -> Result<(), GitWriteError> {
        if diff.side != DiffSide::Unstaged {
            return Err(GitWriteError::NoHunk);
        }
        self.validate_reviewed_hunk(repo, diff, hunk).await?;
        let patch = diff.hunk_patch(hunk);
        self.apply_worktree_patch(repo, &patch, true).await
    }

    async fn apply_worktree_patch(
        &self,
        repo: &Path,
        patch: &str,
        reverse: bool,
    ) -> Result<(), GitWriteError> {
        let mut args = vec!["apply", "--whitespace=nowarn"];
        if reverse {
            args.push("--reverse");
        }
        args.push("-");
        let mut child = git_command(repo)
            .args(args)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        if let Some(mut input) = child.stdin.take() {
            input.write_all(patch.as_bytes()).await?;
        }
        let output = child.wait_with_output().await?;
        summarize_remote(output, "discard-hunk").map(|_| ())
    }
}
