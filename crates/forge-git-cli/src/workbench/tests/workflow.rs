use super::*;

async fn series(root: &Path) -> Vec<GitItem> {
    let first = git(root, &["rev-parse", "HEAD~2"]);
    CliWriteBackend
        .query(root, GitQuery::InteractiveRebase(first.trim().into()))
        .await
        .unwrap()
        .0
}

fn linear(root: &Path) {
    for name in ["one", "two", "three"] {
        fs::write(root.join(name), name).unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", name]);
    }
}

#[tokio::test]
async fn interactive_rebase_reorders_combines_and_backs_up() {
    for verb in ["fixup", "squash", "drop", "pick"] {
        let dir = fixture();
        let root = dir.path();
        linear(root);
        let head = git(root, &["rev-parse", "HEAD"]);
        let mut rows = series(root).await;
        rows.swap(0, 1);
        assert!(rows[2].set_rebase_action(verb));
        let plan = GitPlan::interactive_rebase(rows.iter()).unwrap();
        CliWriteBackend
            .action(root, GitAction::Execute(Box::new(plan)))
            .await
            .unwrap();
        assert_eq!(
            git(
                root,
                &["rev-parse", &format!("recovery/rebase-{}", &head[..12])]
            ),
            head
        );
        let log = git(root, &["log", "--reverse", "--format=%s"]);
        assert!(log.starts_with("base\ntwo\none\n"), "{log}");
        assert_eq!(log.lines().count(), if verb == "pick" { 4 } else { 3 });
        assert_eq!(root.join("three").exists(), verb != "drop");
        assert_eq!(
            git(root, &["log", "-1", "--format=%B"]).contains("three"),
            matches!(verb, "squash" | "pick")
        );
    }
}

#[tokio::test]
async fn interactive_rebase_conflict_can_abort_to_original_head() {
    let dir = fixture();
    let root = dir.path();
    for body in ["one", "two", "three"] {
        fs::write(root.join("a.txt"), body).unwrap();
        git(root, &["commit", "-qam", body]);
    }
    let head = git(root, &["rev-parse", "HEAD"]);
    let mut rows = series(root).await;
    rows.swap(0, 1);
    let rewrite = GitPlan::interactive_rebase(rows.iter()).unwrap();
    assert!(CliWriteBackend.execute_plan(root, &rewrite).await.is_err());
    assert!(!git(root, &["ls-files", "-u"]).is_empty());
    let abort = plan(root, GitQuery::Operations, "git rebase --abort").await;
    CliWriteBackend.action(root, abort).await.unwrap();
    assert_eq!(git(root, &["rev-parse", "HEAD"]), head);
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "three");
}

#[tokio::test]
async fn interactive_rebase_rejects_unsafe_drafts_and_stale_checkout() {
    let dir = fixture();
    let root = dir.path();
    linear(root);
    let mut rows = series(root).await;
    assert!(GitPlan::interactive_rebase(rows.iter()).is_err());
    assert!(!rows[0].set_rebase_action("exec"));
    rows[0].set_rebase_action("drop");
    rows[1].set_rebase_action("fixup");
    assert!(GitPlan::interactive_rebase(rows.iter()).is_err());
    rows[1].set_rebase_action("pick");
    assert!(GitPlan::interactive_rebase(rows[..2].iter()).is_err());
    let plan = GitPlan::interactive_rebase(rows.iter()).unwrap();
    fs::write(root.join("one"), "modified").unwrap();
    assert!(CliWriteBackend.execute_plan(root, &plan).await.is_err());
    git(root, &["commit", "-qam", "new head"]);
    assert!(CliWriteBackend.execute_plan(root, &plan).await.is_err());
    assert!(git(root, &["branch", "--list", "recovery/*"]).is_empty());
}

async fn plan(root: &Path, query: GitQuery, prefix: &str) -> GitAction {
    let (rows, detail) = CliWriteBackend.query(root, query).await.unwrap();
    let row = rows
        .into_iter()
        .find(|r| r.label.starts_with(prefix))
        .unwrap_or_else(|| panic!("Missing {prefix}: {detail}"));
    GitAction::Execute(row.plan.unwrap())
}

fn diverge(root: &Path, conflict: bool) {
    git(root, &["switch", "-qc", "feature"]);
    fs::write(root.join("a.txt"), "feature\n").unwrap();
    git(root, &["commit", "-qam", "feature"]);
    git(root, &["switch", "-q", "main"]);
    fs::write(
        root.join(if conflict { "a.txt" } else { "main.txt" }),
        "main\n",
    )
    .unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "main"]);
}

fn feature() -> GitQuery {
    GitQuery::Integration("refs/heads/feature".into())
}

#[tokio::test]
async fn compare_diverged_and_integrate() {
    for mode in ["Merge", "Squash", "Rebase"] {
        let dir = fixture();
        let root = dir.path();
        diverge(root, false);
        let head = git(root, &["rev-parse", "HEAD"]);
        let (choices, detail) = CliWriteBackend.query(root, feature()).await.unwrap();
        assert!(detail.contains("Current only: 1") && detail.contains("Target only: 1"));
        assert!(detail.contains("a.txt") && detail.contains("main.txt"));
        assert!(!choices.iter().any(|r| r.label.starts_with("Fast-forward")));
        assert_eq!(git(root, &["rev-parse", "HEAD"]), head);
        CliWriteBackend
            .action(root, plan(root, feature(), mode).await)
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "feature\n");
        assert!(root.join("main.txt").exists());
        match mode {
            "Squash" => {
                assert_eq!(git(root, &["rev-parse", "HEAD"]), head);
                assert_eq!(
                    git(root, &["diff", "--cached", "--name-only"]).trim(),
                    "a.txt"
                );
            }
            "Merge" => assert_eq!(
                git(root, &["rev-parse", "HEAD^2"]),
                git(root, &["rev-parse", "feature"])
            ),
            _ => assert_eq!(
                git(root, &["rev-parse", "HEAD^"]),
                git(root, &["rev-parse", "feature"])
            ),
        }
    }
}

#[tokio::test]
async fn interrupted_merge_and_rebase_are_recoverable() {
    for (mode, command, verb) in [
        ("Merge", "merge", "abort"),
        ("Merge", "merge", "continue"),
        ("Rebase", "rebase", "skip"),
        ("Rebase", "rebase", "continue"),
        ("Rebase", "rebase", "abort"),
    ] {
        let dir = fixture();
        let root = dir.path();
        diverge(root, true);
        let before = git(root, &["rev-parse", "HEAD"]);
        assert!(CliWriteBackend
            .action(root, plan(root, feature(), mode).await)
            .await
            .is_err());
        if verb == "continue" {
            fs::write(root.join("a.txt"), "resolved\n").unwrap();
            git(root, &["add", "a.txt"]);
        }
        let resume = plan(
            root,
            GitQuery::Operations,
            &format!("git {command} --{verb}"),
        )
        .await;
        CliWriteBackend.action(root, resume.clone()).await.unwrap();
        assert!(CliWriteBackend.action(root, resume).await.is_err());
        assert!(CliWriteBackend
            .query(root, GitQuery::Operations)
            .await
            .unwrap()
            .0
            .is_empty());
        assert_eq!(git(root, &["branch", "--show-current"]).trim(), "main");
        if verb == "abort" {
            assert_eq!(git(root, &["rev-parse", "HEAD"]), before);
        }
        if verb == "continue" {
            assert_eq!(
                fs::read_to_string(root.join("a.txt")).unwrap(),
                "resolved\n"
            );
        }
    }
}

#[tokio::test]
async fn remote_tracking_and_upstream_use_exact_ref() {
    let dir = fixture();
    let root = dir.path();
    git(root, &["remote", "add", "origin", "."]);
    git(
        root,
        &["update-ref", "refs/remotes/origin/team/new", "HEAD"],
    );
    git(
        root,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/team/new",
        ],
    );
    let (rows, _) = CliWriteBackend
        .query(root, GitQuery::RemoteBranches)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    let query = GitQuery::Integration(rows[0].id.clone());
    for name in ["Set upstream", "Create and switch"] {
        CliWriteBackend
            .action(root, plan(root, query.clone(), name).await)
            .await
            .unwrap();
        assert_eq!(
            git(root, &["rev-parse", "--symbolic-full-name", "@{upstream}"]).trim(),
            rows[0].id
        );
    }
    assert_eq!(git(root, &["branch", "--show-current"]).trim(), "team/new");
}

#[tokio::test]
async fn fast_forward_rejects_moved_target_changed_worktree_or_branch() {
    let dir = fixture();
    let root = dir.path();
    git(root, &["switch", "-qc", "feature"]);
    git(root, &["commit", "-qm", "one", "--allow-empty"]);
    git(root, &["switch", "-q", "main"]);
    let ff = plan(root, feature(), "Fast-forward").await;
    git(root, &["switch", "-qc", "other"]);
    assert!(CliWriteBackend.action(root, ff.clone()).await.is_err());
    git(root, &["switch", "-q", "main"]);
    fs::write(root.join("a.txt"), "unsaved").unwrap();
    assert!(CliWriteBackend.action(root, ff.clone()).await.is_err());
    git(root, &["restore", "a.txt"]);
    git(root, &["switch", "-q", "feature"]);
    git(root, &["commit", "-qm", "two", "--allow-empty"]);
    git(root, &["switch", "-q", "main"]);
    assert!(CliWriteBackend.action(root, ff).await.is_err());
    CliWriteBackend
        .action(root, plan(root, feature(), "Fast-forward").await)
        .await
        .unwrap();
    assert_eq!(
        git(root, &["rev-parse", "HEAD"]),
        git(root, &["rev-parse", "feature"])
    );
}

#[tokio::test]
async fn reflog_and_undo_preserve_files_and_pin_object() {
    for mode in ["Soft", "Mixed"] {
        let dir = fixture();
        let root = dir.path();
        assert!(CliWriteBackend
            .query(root, GitQuery::UndoCommit)
            .await
            .is_err());
        let base = git(root, &["rev-parse", "HEAD"]);
        fs::write(root.join("a.txt"), "new\n").unwrap();
        git(root, &["commit", "-qam", "new"]);
        let recent = CliWriteBackend
            .query(root, GitQuery::Reflog)
            .await
            .unwrap()
            .0[0]
            .id
            .clone();
        let action = plan(root, GitQuery::UndoCommit, mode).await;
        CliWriteBackend.action(root, action.clone()).await.unwrap();
        assert!(CliWriteBackend.action(root, action).await.is_err());
        assert_eq!(git(root, &["rev-parse", "HEAD"]), base);
        assert_eq!(
            git(root, &["diff", "--cached", "--name-only"]).is_empty(),
            mode == "Mixed"
        );
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "new\n");
        CliWriteBackend
            .action(
                root,
                plan(root, GitQuery::Recover(recent.clone()), "Create").await,
            )
            .await
            .unwrap();
        assert_eq!(
            git(root, &["rev-parse", &format!("recovery/{}", &recent[..12])]).trim(),
            recent
        );
    }
}

#[tokio::test]
async fn linked_worktree_operations_are_private_and_reject_cross_checkout() {
    let dir = fixture();
    let root = dir.path();
    diverge(root, true);
    let other = tempfile::tempdir().unwrap();
    let linked = other.path().join("linked");
    git(
        root,
        &["worktree", "add", "-qb", "linked", linked.to_str().unwrap()],
    );
    assert!(CliWriteBackend
        .action(&linked, GitAction::CherryPick("feature".into()))
        .await
        .is_err());
    let abort = plan(&linked, GitQuery::Operations, "git cherry-pick --abort").await;
    assert!(CliWriteBackend
        .query(root, GitQuery::Operations)
        .await
        .unwrap()
        .0
        .is_empty());
    assert!(CliWriteBackend.action(root, abort.clone()).await.is_err());
    CliWriteBackend.action(&linked, abort).await.unwrap();
    assert!(git(&linked, &["status", "--porcelain"]).is_empty());
}

#[tokio::test]
async fn recovery_rejects_replaced_staged_content_with_same_status() {
    let dir = fixture();
    let root = dir.path();
    git(root, &["commit", "-qm", "extra", "--allow-empty"]);
    fs::write(root.join("a.txt"), "reviewed").unwrap();
    git(root, &["add", "a.txt"]);
    let reset = plan(root, GitQuery::UndoCommit, "Mixed").await;
    fs::write(root.join("a.txt"), "new content").unwrap();
    git(root, &["add", "a.txt"]);
    assert!(CliWriteBackend.action(root, reset).await.is_err());
    assert_eq!(git(root, &["show", ":a.txt"]), "new content");
}

#[tokio::test]
async fn folder_summary_is_literal_and_separates_index() {
    let dir = fixture();
    let root = dir.path();
    fs::create_dir(root.join("[x]")).unwrap();
    fs::write(root.join("[x]/one"), "one\n").unwrap();
    git(root, &["add", "."]);
    fs::write(root.join("[x]/one"), "two\n").unwrap();
    fs::write(root.join("[x]/new"), "three").unwrap();
    fs::write(root.join("a.txt"), "outside").unwrap();
    let (_, text) = CliWriteBackend
        .query(root, GitQuery::Summary("[x]".into()))
        .await
        .unwrap();
    assert_eq!(text.matches("[x]/one").count(), 2);
    assert!(text.contains("Untracked (1)") && text.contains("[x]/new"));
    assert!(!text.contains("a.txt"));
}
