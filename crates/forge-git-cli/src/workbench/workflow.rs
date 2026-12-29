//! Read-only review and execution of a single, confirmed Git operation.
use super::*;
use std::sync::Arc;
mod rebase;

type View = Result<(Vec<GitItem>, String), GitWriteError>;

fn rejected(message: &str) -> GitWriteError {
    GitWriteError::Command {
        op: "review",
        code: -1,
        stderr: message.into(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Checkout {
    dir: PathBuf,
    branch: String,
    head: String,
    operation: Option<Progress>,
    index: Arc<[u8]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Progress {
    pub(super) command: &'static str,
    step: String,
}

pub(super) fn progress(dir: &Path) -> Result<Option<Progress>, GitWriteError> {
    for (marker, command, files) in [
        (
            "rebase-merge",
            "rebase",
            &["head-name", "orig-head", "onto", "msgnum", "stopped-sha"][..],
        ),
        ("rebase-apply/applying", "am", &["rebase-apply/next"][..]),
        (
            "rebase-apply",
            "rebase",
            &["head-name", "orig-head", "onto", "next", "original-commit"][..],
        ),
        ("MERGE_HEAD", "merge", &["MERGE_HEAD"][..]),
        ("CHERRY_PICK_HEAD", "cherry-pick", &["CHERRY_PICK_HEAD"][..]),
        ("REVERT_HEAD", "revert", &["REVERT_HEAD"][..]),
        ("sequencer", "sequencer", &["head", "todo"][..]),
    ] {
        let entry = dir.join(marker);
        if !entry.try_exists()? {
            continue;
        }
        let base = if entry.is_dir() { entry.as_path() } else { dir };
        let mut step = String::new();
        for file in files {
            let path = base.join(file);
            if path.try_exists()? {
                step.push_str(&std::fs::read_to_string(path)?);
                step.push('\0');
            }
        }
        let command = if command == "sequencer" {
            if step.contains("revert ") {
                "revert"
            } else {
                "cherry-pick"
            }
        } else {
            command
        };
        return Ok(Some(Progress { command, step }));
    }
    Ok(None)
}

#[derive(Clone, Debug)]
enum Action {
    Step(rebase::Step),
    Rewrite(rebase::Rewrite),
    Integrate {
        reference: String,
        oid: String,
        mode: Mode,
    },
    Recover {
        oid: String,
        mode: Restore,
    },
    Resume(&'static str),
}

#[derive(Clone, Copy, Debug)]
enum Mode {
    Merge,
    FastForward,
    Squash,
    Rebase,
    Track,
    Upstream,
}

#[derive(Clone, Debug)]
enum Restore {
    Branch(String),
    Soft,
    Mixed,
}

#[derive(Clone, Debug)]
pub struct GitPlan {
    checkout: Checkout,
    action: Action,
    confirmation: String,
}

impl GitPlan {
    pub fn confirmation(&self) -> &str {
        &self.confirmation
    }

    pub fn changes_files(&self) -> bool {
        matches!(
            self.action,
            Action::Resume(_)
                | Action::Rewrite(_)
                | Action::Integrate {
                    mode: Mode::Track
                        | Mode::FastForward
                        | Mode::Merge
                        | Mode::Squash
                        | Mode::Rebase,
                    ..
                }
        )
    }
}

impl Checkout {
    fn choice(&self, label: &str, action: Action, note: &str) -> GitItem {
        let branch = if self.branch.is_empty() {
            "detached HEAD"
        } else {
            &self.branch
        };
        let confirmation = format!("{label}?\nCurrent: {branch} @ {}\n{note}", self.head);
        GitItem {
            id: label.into(),
            label: label.into(),
            path: None,
            plan: Some(Box::new(GitPlan {
                checkout: self.clone(),
                action,
                confirmation,
            })),
        }
    }
}

impl CliWriteBackend {
    // Pin all three sides from one index read. Never regenerate conflict
    // markers in the worktree, which may already contain manual resolutions.
    pub(super) async fn conflict_review(&self, repo: &Path, path: String) -> View {
        let entries = self
            .text(
                repo,
                strings(&["--literal-pathspecs", "ls-files", "-u", "-z", "--", &path]),
            )
            .await?;
        let mut stages = [None; 3];
        for entry in entries.split_terminator('\0') {
            let Some((header, name)) = entry.split_once('\t') else {
                return Err(rejected("Invalid unmerged index entry"));
            };
            if name != path {
                continue;
            }
            let mut fields = header.split_whitespace();
            let (Some(mode), Some(oid), Some(stage)) =
                (fields.next(), fields.next(), fields.next())
            else {
                return Err(rejected("Invalid unmerged index entry"));
            };
            let slot = match stage {
                "1" => 0,
                "2" => 1,
                "3" => 2,
                _ => return Err(rejected("Unknown index stage")),
            };
            stages[slot] = Some((mode, oid));
        }
        if stages.iter().all(Option::is_none) {
            return Err(rejected("No longer conflicted. Refresh the conflict list."));
        }
        let mut detail = format!("{path} · Index only · excludes working edits\n");
        let labels = ["Base", "Ours", "Theirs"];
        let mut metadata_only = false;
        for (label, stage) in labels.iter().zip(stages) {
            if let Some((mode, oid)) = stage {
                detail.push_str(&format!("{label}: {mode} {oid}\n"));
                if mode == "160000" {
                    metadata_only = true;
                } else {
                    let size = self.read_arg(repo, &["cat-file", "-s", oid]).await?;
                    metadata_only |= size.parse::<usize>().unwrap_or(usize::MAX) > 512 * 1024;
                }
            } else {
                detail.push_str(&format!("{label}: absent\n"));
            }
        }
        if metadata_only {
            detail.push_str("Submodule or blob over 512 KiB · metadata only");
        } else {
            let pairs = if stages[0].is_some() {
                &[(0, 1), (0, 2)][..]
            } else {
                &[(1, 2)][..]
            };
            for &(left, right) in pairs {
                let (Some((_, a)), Some((_, b))) = (stages[left], stages[right]) else {
                    continue;
                };
                detail.push_str(&format!("\n{} → {}\n", labels[left], labels[right]));
                let patch = self
                    .text(
                        repo,
                        strings(&[
                            "diff",
                            "--no-ext-diff",
                            "--no-textconv",
                            "--no-color",
                            a,
                            b,
                            "--",
                        ]),
                    )
                    .await?;
                if patch.is_empty() {
                    detail.push_str("(identical contents)\n");
                } else {
                    for line in patch.lines().take(2000) {
                        detail.push_str(line);
                        detail.push('\n');
                    }
                    if patch.lines().nth(2000).is_some() {
                        detail.push_str("… truncated after 2000 lines\n");
                    }
                }
            }
        }
        let item = GitItem {
            id: path.clone(),
            label: format!("Open working file · {path}"),
            path: Some(path),
            plan: None,
        };
        Ok((vec![item], detail))
    }

    async fn read_arg(&self, repo: &Path, args: &[&str]) -> Result<String, GitWriteError> {
        Ok(self
            .text(repo, strings(args))
            .await?
            .trim_end_matches(['\n', '\r'])
            .to_owned())
    }

    async fn git_dir(&self, repo: &Path) -> Result<PathBuf, GitWriteError> {
        Ok(PathBuf::from(
            self.read_arg(repo, &["rev-parse", "--absolute-git-dir"])
                .await?,
        ))
    }

    async fn checkout(&self, repo: &Path) -> Result<Checkout, GitWriteError> {
        let dir = self.git_dir(repo).await?;
        let branch = self.read_arg(repo, &["branch", "--show-current"]).await?;
        let head = self
            .read_arg(repo, &["rev-parse", "--verify", "HEAD"])
            .await?;
        let operation = progress(&dir)?;
        // Compare staged object IDs and literal path bytes. A stat refresh of
        // the index file alone should not invalidate the user's review.
        let index = run_git(
            repo,
            "review index",
            strings(&[
                "--no-optional-locks",
                "diff-index",
                "--cached",
                "--raw",
                "--no-abbrev",
                "--no-renames",
                "-z",
                &head,
                "--",
            ]),
        )
        .await?
        .stdout
        .into();
        Ok(Checkout {
            dir,
            branch,
            head,
            operation,
            index,
        })
    }

    pub(super) async fn remote_branches(&self, repo: &Path) -> View {
        let refs = self
            .read_arg(
                repo,
                &[
                    "for-each-ref",
                    "--format=%(symref)%00%(refname)%00%(committerdate:short) %(subject)",
                    "refs/remotes/",
                ],
            )
            .await?;
        let items = refs
            .lines()
            .filter_map(|line| {
                let (id, info) = line.strip_prefix('\0')?.split_once('\0')?;
                let name = id.strip_prefix("refs/remotes/")?;
                Some(GitItem {
                    id: id.into(),
                    label: format!("{name}  {info}"),
                    path: None,
                    plan: None,
                })
            })
            .collect();
        Ok((
            items,
            "Type to filter · Enter compare / track / set upstream / integrate\nFetch first to update remote branches.".into(),
        ))
    }

    pub(super) async fn integration(&self, repo: &Path, target: &str) -> View {
        let current = self.checkout(repo).await?;
        let reference = if target == "@{upstream}" {
            self.read_arg(repo, &["rev-parse", "--symbolic-full-name", "@{upstream}"])
                .await?
        } else {
            target.to_owned()
        };
        if !reference.starts_with("refs/heads/") && !reference.starts_with("refs/remotes/") {
            return Err(rejected("Choose a local or remote branch"));
        }
        let oid = self
            .read_arg(repo, &["show-ref", "--verify", "--hash", &reference])
            .await?;
        let range = format!("{}...{oid}", current.head);
        let counts = self
            .read_arg(repo, &["rev-list", "--left-right", "--count", &range])
            .await?;
        let (ours, theirs) = counts
            .split_once('\t')
            .ok_or_else(|| rejected("Invalid branch counts"))?;
        let commits = self
            .read_arg(
                repo,
                &["log", "--left-right", "--oneline", "-40", &range, "--"],
            )
            .await?;
        let base = run_git_raw(
            repo,
            "merge-base",
            strings(&["merge-base", &current.head, &oid]),
        )
        .await?;
        let mut items = Vec::new();
        let mut detail = format!(
            "{} → {reference} @ {oid}\n< Current only: {ours}    > Target only: {theirs}\n",
            current.branch
        );
        if base.status.success() {
            let base = String::from_utf8_lossy(&base.stdout);
            for (name, tip) in [("Target", &oid), ("Current", &current.head)] {
                let stat = self
                    .read_arg(
                        repo,
                        &[
                            "diff",
                            "--no-ext-diff",
                            "--no-textconv",
                            "--stat=80,52,60",
                            base.trim(),
                            tip,
                            "--",
                        ],
                    )
                    .await?;
                detail.push_str(&format!(
                    "\n{name} changes since common ancestor:\n{stat}\n"
                ));
            }
        } else {
            detail.push_str("No common ancestor. Integration unavailable.\n");
        }
        detail.push_str(&format!("\nExclusive commits (up to 40):\n{commits}"));
        if current.operation.is_some() {
            return Ok((
                items,
                format!("Finish the current Git operation first.\n{detail}"),
            ));
        }
        let mut add = |mode, label: String, note: &str| {
            items.push(current.choice(
                &label,
                Action::Integrate {
                    reference: reference.clone(),
                    oid: oid.clone(),
                    mode,
                },
                &format!("Target: {reference} @ {oid}\n{note}"),
            ));
        };
        if let Some(remote) = reference.strip_prefix("refs/remotes/") {
            if let Some((_, local)) = remote.split_once('/') {
                add(
                    Mode::Track,
                    format!("Create and switch to tracking branch {local}"),
                    "Existing local branches will not be overwritten.",
                );
            }
            if !current.branch.is_empty() {
                add(
                    Mode::Upstream,
                    format!("Set upstream of {} to {remote}", current.branch),
                    "Replaces the tracking configuration. No push.",
                );
            }
        }
        if base.status.success() && !current.branch.is_empty() && theirs != "0" {
            if ours == "0" {
                add(
                    Mode::FastForward,
                    "Fast-forward only".into(),
                    "Move this branch to the target, without a merge commit.",
                );
            }
            add(
                Mode::Merge,
                "Merge into current branch".into(),
                "May create a merge commit or stop for conflicts.",
            );
            add(
                Mode::Squash,
                "Squash into index".into(),
                "Stages combined changes without committing. A squash has no merge --abort.",
            );
            add(
                Mode::Rebase,
                "Rebase current branch onto target".into(),
                "Rewrites local commits and may flatten merges. Avoid rewriting published commits. No push.",
            );
        }
        Ok((items, detail))
    }

    pub(super) async fn operations(&self, repo: &Path) -> View {
        let status = self
            .read_arg(repo, &["status", "--short", "--branch"])
            .await?;
        // An unborn branch and a squash conflict can both lack sequencer metadata.
        if progress(&self.git_dir(repo).await?)?.is_none() {
            if !self
                .read_arg(repo, &["ls-files", "-u", "-z"])
                .await?
                .is_empty()
            {
                return Ok((
                    vec![],
                    format!(
                        "Unmerged paths without an active sequencer · C open conflicts\n{status}"
                    ),
                ));
            }
            return Ok((vec![], format!("No Git operation in progress.\n{status}")));
        }
        let current = self.checkout(repo).await?;
        let Some(active) = &current.operation else {
            return Err(rejected("Operation ended. Refresh the panel."));
        };
        let cmd = active.command;
        let mut items = vec![];
        for (verb, note) in [
            (
                "continue",
                "Review the index first. This may commit all staged changes.",
            ),
            (
                "abort",
                "Abandons the operation. Conflict resolutions and subsequent edits may be lost.",
            ),
            (
                "skip",
                "Drops the current patch and its resolution. This may discard changes.",
            ),
        ] {
            if cmd == "merge" && verb == "skip" {
                continue;
            }
            items.push(current.choice(&format!("git {cmd} --{verb}"), Action::Resume(verb), note));
        }
        Ok((
            items,
            format!("{cmd} in progress · C open conflicts · Ctrl+R refresh\n{status}"),
        ))
    }

    pub(super) async fn reflog(&self, repo: &Path) -> View {
        let entries = self
            .read_arg(
                repo,
                &[
                    "reflog",
                    "show",
                    "-200",
                    "--format=%H%x00%gd %h %gs",
                    "HEAD",
                ],
            )
            .await?;
        let rows = entries
            .lines()
            .filter_map(|line| {
                let (oid, label) = line.split_once('\0')?;
                Some(GitItem {
                    id: oid.into(),
                    label: label.into(),
                    path: None,
                    plan: None,
                })
            })
            .collect();
        Ok((
            rows,
            "Last 200 HEAD movements · Enter compare / create recovery branch / soft or mixed reset\nReflog cannot recover uncommitted edits.".into(),
        ))
    }

    pub(super) async fn recovery(&self, repo: &Path, target: Option<String>) -> View {
        let current = self.checkout(repo).await?;
        let undo = target.is_none();
        let oid = match target {
            Some(id)
                if id.len() == current.head.len() && id.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                id
            }
            Some(_) => return Err(rejected("Invalid recovery object")),
            None => self
                .read_arg(repo, &["rev-parse", "--verify", "HEAD^1"])
                .await
                .map_err(|_| rejected("No parent commit. Cannot undo the initial commit."))?,
        };
        let diff = self
            .read_arg(
                repo,
                &[
                    "diff",
                    "--stat",
                    "--no-ext-diff",
                    "--no-textconv",
                    &current.head,
                    &oid,
                    "--",
                ],
            )
            .await?;
        let subject = self
            .read_arg(repo, &["log", "-1", "--format=%h %s", &oid, "--"])
            .await?;
        let save = if undo { &current.head } else { &oid };
        let name = format!("recovery/{}", &save[..12]);
        let mut items = vec![current.choice(
            &format!("Create {name}"),
            Action::Recover {
                oid: save.clone(),
                mode: Restore::Branch(name.clone()),
            },
            &format!("Create a branch at {save}. Keep the current checkout."),
        )];
        if current.operation.is_none() && !current.branch.is_empty() && current.head != oid {
            for (mode, label, warning) in [
                (Restore::Soft, "Soft reset · keep index and files", ""),
                (
                    Restore::Mixed,
                    "Mixed reset · replace index, keep files",
                    "\nAny staged-only edits absent from disk can be lost.",
                ),
            ] {
                items.push(current.choice(
                    label,
                    Action::Recover { oid: oid.clone(), mode },
                    &format!("Move {} to {oid}. Rewrites branch history. Avoid resetting published commits. No push.{warning}", current.branch),
                ));
            }
        }
        let staged = self
            .read_arg(
                repo,
                &[
                    "diff",
                    "--cached",
                    "--stat",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--",
                ],
            )
            .await?;
        Ok((
            items,
            format!("HEAD {} → {subject}\nWorking files are preserved.\nStaged now:\n{staged}\nCommitted differences:\n{diff}", current.head),
        ))
    }

    pub(super) async fn change_summary(&self, repo: &Path, path: &str) -> View {
        let mut detail = format!("Scope: {path}\n");
        for (label, extra) in [("Staged", vec!["--cached"]), ("Unstaged", vec![])] {
            let mut args = strings(&[
                "--literal-pathspecs",
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--stat",
            ]);
            args.extend(strings(&extra));
            args.extend(strings(&["--", path]));
            let stat = self.text(repo, args).await?;
            detail.push_str(&format!(
                "\n{label}\n{}",
                if stat.is_empty() { "(none)\n" } else { &stat }
            ));
        }
        let files = self
            .text(
                repo,
                strings(&[
                    "--literal-pathspecs",
                    "ls-files",
                    "--others",
                    "--exclude-standard",
                    "--",
                    path,
                ]),
            )
            .await?;
        detail.push_str(&format!("\nUntracked ({})\n{files}", files.lines().count()));
        Ok((vec![], detail))
    }

    pub(super) async fn execute_plan(
        &self,
        repo: &Path,
        plan: &GitPlan,
    ) -> Result<String, GitWriteError> {
        let current = self.checkout(repo).await?;
        if current != plan.checkout {
            return Err(rejected(
                "Worktree, HEAD, index or operation changed. Review again.",
            ));
        }
        let mut sequence = None;
        let args = match &plan.action {
            Action::Step(_) => return Err(rejected("Review the complete rebase first")),
            Action::Rewrite(rewrite) => {
                sequence = Some(rewrite.todo.as_str());
                self.prepare_rebase(repo, &current, rewrite).await?
            }
            Action::Integrate {
                reference,
                oid,
                mode,
            } => {
                if self
                    .read_arg(repo, &["show-ref", "--verify", "--hash", reference])
                    .await?
                    != *oid
                {
                    return Err(rejected("Branch moved. Review again."));
                }
                if !matches!(mode, Mode::Upstream)
                    && !self
                        .read_arg(repo, &["status", "--porcelain", "--untracked-files=no"])
                        .await?
                        .is_empty()
                {
                    return Err(rejected(
                        "Commit or stash tracked changes before switching or integrating.",
                    ));
                }
                match mode {
                    Mode::Track => {
                        let (_, local) = reference
                            .strip_prefix("refs/remotes/")
                            .and_then(|r| r.split_once('/'))
                            .ok_or_else(|| rejected("Invalid remote branch"))?;
                        if local.starts_with('-') {
                            return Err(rejected("Invalid tracking branch name"));
                        }
                        strings(&[
                            "switch",
                            "--no-overwrite-ignore",
                            "--track",
                            "-c",
                            local,
                            reference,
                        ])
                    }
                    Mode::Upstream => strings(&[
                        "branch",
                        &format!("--set-upstream-to={reference}"),
                        "--",
                        &current.branch,
                    ]),
                    Mode::FastForward => {
                        strings(&["merge", "--ff-only", "--no-overwrite-ignore", oid])
                    }
                    Mode::Merge => strings(&["merge", "--no-edit", "--no-overwrite-ignore", oid]),
                    Mode::Squash => strings(&[
                        "merge",
                        "--squash",
                        "--no-commit",
                        "--no-overwrite-ignore",
                        oid,
                    ]),
                    Mode::Rebase => strings(&[
                        "-c",
                        "rebase.updateRefs=false",
                        "rebase",
                        "--no-autostash",
                        oid,
                    ]),
                }
            }
            Action::Recover { oid, mode } => match mode {
                Restore::Branch(name) => strings(&["branch", "--", name, oid]),
                Restore::Soft => strings(&["reset", "--soft", oid, "--"]),
                Restore::Mixed => strings(&["reset", "--mixed", oid, "--"]),
            },
            Action::Resume(verb) => {
                let active = current
                    .operation
                    .ok_or_else(|| rejected("Operation ended"))?;
                strings(&[active.command, &format!("--{verb}")])
            }
        };
        let output = if let Some(todo) = sequence {
            // Only fixed verbs and full object IDs enter the todo. Git supplies
            // the editor filename as a positional argument, including spaces.
            git_command(repo)
                .args(args)
                .env("GIT_EDITOR", "true")
                .env("FORGE_REBASE_TODO", todo)
                .env(
                    "GIT_SEQUENCE_EDITOR",
                    r#"sh -c 'printf "%s" "$FORGE_REBASE_TODO" > "$1"' forge"#,
                )
                .kill_on_drop(true)
                .output()
                .await?
        } else {
            run_git_raw(repo, "workflow", args).await?
        };
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            return Err(rejected(&format!(
                "Check Git operations / Conflicts. {}\n{}",
                stderr.trim(),
                stdout.trim()
            )));
        }
        Ok(format!(
            "Completed: {}",
            plan.confirmation
                .lines()
                .next()
                .unwrap_or_default()
                .trim_end_matches('?')
        ))
    }
}
