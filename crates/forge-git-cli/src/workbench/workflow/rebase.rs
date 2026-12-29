use super::*;

#[derive(Debug)]
struct Series {
    base: String,
    commits: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub(super) struct Step {
    series: Arc<Series>,
    index: usize,
    verb: &'static str,
}

impl Step {
    fn label(&self) -> String {
        let (oid, subject) = &self.series.commits[self.index];
        format!("{:<6} {}  {subject}", self.verb, &oid[..10])
    }
}

#[derive(Clone, Debug)]
pub(super) struct Rewrite {
    base: String,
    backup: String,
    pub(super) todo: String,
}

impl GitItem {
    pub fn set_rebase_action(&mut self, action: &str) -> bool {
        let Some(Action::Step(step)) = self.plan.as_mut().map(|plan| &mut plan.action) else {
            return false;
        };
        let Some(verb) = ["pick", "fixup", "squash", "drop"]
            .into_iter()
            .find(|&v| v == action)
        else {
            return false;
        };
        step.verb = verb;
        self.label = step.label();
        true
    }
}

impl GitPlan {
    pub fn interactive_rebase<'a>(
        rows: impl Iterator<Item = &'a GitItem>,
    ) -> Result<Self, GitWriteError> {
        let mut steps = Vec::new();
        for row in rows {
            let Some(GitPlan {
                checkout,
                action: Action::Step(step),
                ..
            }) = row.plan.as_deref()
            else {
                return Err(rejected("Invalid rebase row"));
            };
            steps.push((checkout, step));
        }
        let Some(&(checkout, first)) = steps.first() else {
            return Err(rejected("Empty rebase"));
        };
        let series = &first.series;
        let mut seen = vec![false; series.commits.len()];
        let mut todo = String::new();
        let mut summary = String::new();
        let mut kept = false;
        let mut changed = false;
        for (position, (_, step)) in steps.into_iter().enumerate() {
            if !Arc::ptr_eq(series, &step.series) || std::mem::replace(&mut seen[step.index], true)
            {
                return Err(rejected("Mixed or duplicate rebase rows"));
            }
            if matches!(step.verb, "fixup" | "squash") && !kept {
                return Err(rejected("Fixup and squash need an earlier retained commit"));
            }
            kept |= step.verb == "pick";
            changed |= step.index != position || step.verb != "pick";
            todo.push_str(&format!("{} {}\n", step.verb, series.commits[step.index].0));
            summary.push_str(&format!("{}\n", step.label()));
        }
        if !kept || seen.contains(&false) {
            return Err(rejected("Include every row and keep at least one pick"));
        }
        if !changed {
            return Err(rejected("Reorder commits or change a pick before applying"));
        }
        let backup = format!("recovery/rebase-{}", &checkout.head[..12]);
        Ok(Self {
            checkout: checkout.clone(),
            confirmation: format!(
                "Rewrite {}? Published commits may diverge.\nBackup: {backup}\n{}",
                checkout.branch,
                summary.trim_end()
            ),
            action: Action::Rewrite(Rewrite {
                base: series.base.clone(),
                backup,
                todo,
            }),
        })
    }
}

impl CliWriteBackend {
    pub(in crate::workbench) async fn rebase_series(&self, repo: &Path, first: &str) -> View {
        let checkout = self.checkout(repo).await?;
        if checkout.branch.is_empty() || checkout.operation.is_some() {
            return Err(rejected(
                "Switch to a branch and finish any current operation first",
            ));
        }
        let log = self
            .text(
                repo,
                strings(&[
                    "log",
                    "--first-parent",
                    "--no-show-signature",
                    "-50",
                    "-z",
                    "--format=%H %P%x00%s",
                    &checkout.head,
                    "--",
                ]),
            )
            .await?;
        let mut fields = log.split_terminator('\0');
        let mut commits = Vec::new();
        let base = loop {
            let Some(header) = fields.next() else {
                return Err(rejected("Select a commit in the latest 50 on this branch"));
            };
            let mut ids = header.split_whitespace();
            let (Some(oid), Some(parent), None) = (ids.next(), ids.next(), ids.next()) else {
                return Err(rejected(
                    "Choose a linear range after the root or last merge",
                ));
            };
            if ![oid, parent].iter().all(|id| {
                id.len() == checkout.head.len() && id.bytes().all(|b| b.is_ascii_hexdigit())
            }) {
                return Err(rejected("Invalid rebase object ID"));
            }
            let subject = fields
                .next()
                .ok_or_else(|| rejected("Missing commit subject"))?;
            commits.push((oid.to_owned(), subject.to_owned()));
            if oid == first {
                break parent.to_owned();
            }
        };
        commits.reverse();
        let series = Arc::new(Series { base, commits });
        let rows = (0..series.commits.len())
            .map(|index| {
                let step = Step {
                    series: series.clone(),
                    index,
                    verb: "pick",
                };
                let label = step.label();
                let mut item = checkout.choice(&label, Action::Step(step), "");
                item.id = series.commits[index].0.clone();
                item
            })
            .collect();
        Ok((rows, "Oldest first · J/K move · p pick · f fixup · s squash · d drop · Enter review\nFixup keeps the earlier message. Squash combines messages.".into()))
    }

    pub(super) async fn prepare_rebase(
        &self,
        repo: &Path,
        current: &Checkout,
        rewrite: &Rewrite,
    ) -> Result<Vec<String>, GitWriteError> {
        if !self
            .read_arg(repo, &["status", "--porcelain", "--untracked-files=normal"])
            .await?
            .is_empty()
        {
            return Err(rejected(
                "Commit or stash local changes and untracked files before rewriting",
            ));
        }
        // Create-only. A retry after abort can reuse the same intact backup.
        let reference = format!("refs/heads/{}", rewrite.backup);
        let result = run_git_raw(
            repo,
            "backup",
            strings(&["update-ref", &reference, &current.head, ""]),
        )
        .await?;
        if !result.status.success()
            && self
                .read_arg(repo, &["show-ref", "--verify", "--hash", &reference])
                .await?
                != current.head
        {
            return Err(rejected("Recovery branch already points elsewhere"));
        }
        Ok(strings(&[
            "-c",
            "rebase.updateRefs=false",
            "-c",
            "rebase.autoSquash=false",
            "rebase",
            "--interactive",
            "--no-autostash",
            "--no-rebase-merges",
            "--no-fork-point",
            "--no-update-refs",
            &rewrite.base,
            "--",
        ]))
    }
}
