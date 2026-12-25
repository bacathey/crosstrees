//! Non-invasive local merges for pull-request landing (ADR 0023).
//!
//! Merges are computed with git plumbing (`merge-tree --write-tree` +
//! `commit-tree` + `update-ref`), so the operator's checkout is never
//! touched and a conflict aborts cleanly instead of leaving a half-merged
//! worktree. Requires git ≥ 2.38.

use std::path::Path;
use std::process::Stdio;

use crate::workspace::WorkspaceError;

/// Run a git command, captured. `kill_on_drop` keeps strays from lingering.
async fn git(args: &[&str], cwd: Option<&Path>) -> Result<String, WorkspaceError> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let output = cmd.output().await?;
    if !output.status.success() {
        return Err(WorkspaceError::Git(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// Merge `source` into `target` without a working tree. Returns the merge
/// commit's oid. An `Error` with "conflict" in the message means the merges
/// do not apply cleanly and the target was left untouched.
pub async fn merge_branches(
    repo: &Path,
    source: &str,
    target: &str,
    message: &str,
) -> Result<String, WorkspaceError> {
    if source == target {
        return Err(WorkspaceError::Git(
            "refusing to merge a branch into itself".to_string(),
        ));
    }
    // Both refs must exist; rev-parse doubles as the old-oid for the CAS.
    let target_old = git(&["rev-parse", "--verify", target], Some(repo))
        .await?
        .trim()
        .to_string();
    let _source = git(&["rev-parse", "--verify", source], Some(repo)).await?;

    // Already merged: source is an ancestor of target. Nothing to do —
    // report the target's current tip as the (no-op) landing point.
    let already = tokio::process::Command::new("git")
        .args(["merge-base", "--is-ancestor", source, target])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .current_dir(repo)
        .output()
        .await?;
    if already.status.success() {
        return Ok(target_old);
    }

    // Compute the merge result as a tree. Exit 1 = conflicts (the tree is
    // still written to the object db, but we refuse to commit it).
    let merged = tokio::process::Command::new("git")
        .args(["merge-tree", "--write-tree", target, source])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .current_dir(repo)
        .output()
        .await?;
    if !merged.status.success() {
        let stderr = String::from_utf8_lossy(&merged.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&merged.stdout);
        let conflicted = stdout.lines().skip(1).any(|l| l.starts_with("CONFLICT"))
            || stderr.contains("CONFLICT");
        let detail = if conflicted {
            "merge conflict — resolve the branches before merging".to_string()
        } else if !stderr.is_empty() {
            stderr
        } else {
            "merge-tree failed (is git ≥ 2.38?)".to_string()
        };
        return Err(WorkspaceError::Git(detail));
    }
    // The tree oid line comes first; conflict info (if any) follows after a
    // blank line. Older/odd outputs are tolerated by taking line one.
    let tree = String::from_utf8_lossy(&merged.stdout);
    let tree = tree.lines().next().unwrap_or("").trim().to_string();

    let commit = git(
        &[
            "commit-tree",
            &tree,
            "-p",
            &target_old,
            "-p",
            source,
            "-m",
            message,
        ],
        Some(repo),
    )
    .await?
    .trim()
    .to_string();

    // CAS: move the target ref only if it is still where we computed from.
    git(
        &[
            "update-ref",
            &format!("refs/heads/{target}"),
            &commit,
            &target_old,
        ],
        Some(repo),
    )
    .await?;
    Ok(commit)
}

/// The branch currently checked out in the operator's repo — the repo's
/// "main" for feature→main PRs. Detached HEAD falls back to `main`.
pub async fn current_branch(repo: &Path) -> Result<String, WorkspaceError> {
    let name = git(&["rev-parse", "--abbrev-ref", "HEAD"], Some(repo))
        .await?
        .trim()
        .to_string();
    if name.is_empty() || name == "HEAD" {
        return Ok("main".to_string());
    }
    Ok(name)
}

/// Ensure a branch exists, creating it from `base` when missing. Returns
/// `true` when the branch was created.
pub async fn ensure_branch(repo: &Path, branch: &str, base: &str) -> Result<bool, WorkspaceError> {
    let exists = tokio::process::Command::new("git")
        .args(["rev-parse", "--verify", &format!("refs/heads/{branch}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .current_dir(repo)
        .output()
        .await?;
    if exists.status.success() {
        return Ok(false);
    }
    git(&["branch", branch, base], Some(repo)).await?;
    Ok(true)
}

/// Whether a git reference exists (local branch, remote-tracking ref, tag).
pub async fn ref_exists(repo: &Path, reference: &str) -> bool {
    let probe = tokio::process::Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", reference])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .current_dir(repo)
        .output()
        .await;
    matches!(probe, Ok(out) if out.status.success())
}

/// Resolve a reference to its commit oid (empty string when unresolvable).
/// Used to notice whether a merge actually moved a branch (ADR 0025 sync
/// tracking).
pub async fn rev_parse(repo: &Path, reference: &str) -> Result<String, WorkspaceError> {
    let out = git(&["rev-parse", "--verify", "--quiet", reference], Some(repo)).await?;
    Ok(out.trim().to_string())
}

/// Whether the repo has an `origin` remote configured — the coordinator's
/// repo in a fleet setup (ADR 0024). Without one, sync/push steps are
/// skipped (single-machine posture).
pub async fn has_origin(repo: &Path) -> Result<bool, WorkspaceError> {
    let probe = tokio::process::Command::new("git")
        .args(["remote", "get-url", "origin"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .current_dir(repo)
        .output()
        .await?;
    Ok(probe.status.success())
}

/// Fetch `origin` so the repo's `origin/*` refs are current. Workers sync
/// before work starts and before pushing work back up (ADR 0024).
pub async fn fetch_origin(repo: &Path) -> Result<(), WorkspaceError> {
    git(&["fetch", "origin"], Some(repo)).await?;
    Ok(())
}

/// Merge the fetched `origin/<branch>` into the branch checked out in
/// `worktree` — a real merge, because the worker's branch is checked out
/// there (ADR 0024: remote updates ride into the working branch *before*
/// the work travels back up). An `Error` containing "conflict" means the
/// sync did not apply cleanly; the merge is aborted and the worktree is
/// left exactly as it was.
pub async fn merge_origin_into_worktree(
    worktree: &Path,
    branch: &str,
) -> Result<(), WorkspaceError> {
    let remote_ref = format!("origin/{branch}");
    // The remote ref must exist (fetch first); rev-parse verifies it.
    git(&["rev-parse", "--verify", &remote_ref], Some(worktree)).await?;
    // Already carried in: nothing to merge.
    let up_to_date = tokio::process::Command::new("git")
        .args(["merge-base", "--is-ancestor", &remote_ref, "HEAD"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .current_dir(worktree)
        .output()
        .await?;
    if up_to_date.status.success() {
        return Ok(());
    }
    let merged = tokio::process::Command::new("git")
        .args(["merge", "--no-edit", &remote_ref])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .current_dir(worktree)
        .output()
        .await?;
    if !merged.status.success() {
        // Leave no half-merged state behind: abort, report, done.
        let _ = git(&["merge", "--abort"], Some(worktree)).await;
        // git writes the merge summary to stdout when it is not a tty,
        // so both streams carry the conflict info — check both.
        let out = String::from_utf8_lossy(&merged.stdout).trim().to_string();
        let err = String::from_utf8_lossy(&merged.stderr).trim().to_string();
        let combined = format!("{out}\n{err}");
        let detail = if combined.contains("CONFLICT") || combined.contains("conflict") {
            format!("sync conflict with {remote_ref} — resolve before landing")
        } else if !combined.trim().is_empty() {
            combined
        } else {
            format!("merge of {remote_ref} failed")
        };
        return Err(WorkspaceError::Git(detail));
    }
    Ok(())
}

/// Push a run's working branch to `origin` (no force). Guard: only
/// `crosstrees/run-*` branches may be pushed — workers never push feature
/// branches or main to the coordinator's repo (ADR 0024).
pub async fn push_working_branch(repo: &Path, branch: &str) -> Result<(), WorkspaceError> {
    if !branch.starts_with("crosstrees/run-") {
        return Err(WorkspaceError::Git(format!(
            "refusing to push {branch} — workers push only crosstrees/run-* working branches"
        )));
    }
    git(
        &["push", "origin", &format!("refs/heads/{branch}")],
        Some(repo),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A throwaway repo on `main` with one commit.
    async fn test_repo(dir: &Path) -> PathBuf {
        let repo = dir.join("repo");
        tokio::fs::create_dir_all(&repo).await.unwrap();
        git(&["init", "-b", "main"], Some(&repo)).await.unwrap();
        git(&["config", "user.email", "test@crosstrees"], Some(&repo))
            .await
            .unwrap();
        git(&["config", "user.name", "Test"], Some(&repo))
            .await
            .unwrap();
        tokio::fs::write(repo.join("README.md"), "# test repo\n")
            .await
            .unwrap();
        git(&["add", "-A"], Some(&repo)).await.unwrap();
        git(&["commit", "-m", "init"], Some(&repo)).await.unwrap();
        repo
    }

    async fn commit_file(repo: &Path, name: &str, content: &str) {
        tokio::fs::write(repo.join(name), content).await.unwrap();
        git(&["add", "-A"], Some(repo)).await.unwrap();
        git(&["commit", "-m", &format!("add {name}")], Some(repo))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn merge_lands_source_on_target_without_touching_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;

        // feature branch with one commit, made without checking out.
        git(&["branch", "crosstrees/feature-1", "main"], Some(&repo))
            .await
            .unwrap();
        // A worktree so we can commit onto the feature branch like a run does.
        let wt = dir.path().join("wt");
        git(
            &[
                "worktree",
                "add",
                "-b",
                "crosstrees/run-9",
                wt.to_str().unwrap(),
                "crosstrees/feature-1",
            ],
            Some(&repo),
        )
        .await
        .unwrap();
        commit_file(&wt, "feature.txt", "work\n").await;
        git(
            &["worktree", "remove", "--force", wt.to_str().unwrap()],
            Some(&repo),
        )
        .await
        .unwrap();

        let merge = merge_branches(&repo, "crosstrees/run-9", "crosstrees/feature-1", "PR !9")
            .await
            .unwrap();

        // The feature branch has the file's blob and a two-parent merge commit.
        let content = git(&["show", "crosstrees/feature-1:feature.txt"], Some(&repo))
            .await
            .unwrap();
        assert_eq!(content.trim(), "work");
        let parents = git(&["rev-list", "--parents", "-1", &merge], Some(&repo))
            .await
            .unwrap();
        assert_eq!(
            parents.split_whitespace().count(),
            3,
            "merge has two parents"
        );

        // The operator's checkout is untouched: still on main, no feature file.
        let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"], Some(&repo))
            .await
            .unwrap();
        assert_eq!(branch.trim(), "main");
        assert!(!repo.join("feature.txt").exists());
    }

    #[tokio::test]
    async fn merge_reports_conflict_and_leaves_target_alone() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;

        // A common ancestor where both sides then edit the same line.
        commit_file(&repo, "shared.txt", "base\n").await;
        git(&["branch", "feat", "main"], Some(&repo)).await.unwrap();
        commit_file(&repo, "shared.txt", "theirs\n").await; // main
        git(&["checkout", "feat"], Some(&repo)).await.unwrap();
        commit_file(&repo, "shared.txt", "ours\n").await;
        git(&["checkout", "main"], Some(&repo)).await.unwrap();

        let before = git(&["rev-parse", "main"], Some(&repo)).await.unwrap();
        let err = merge_branches(&repo, "feat", "main", "PR")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("conflict"), "{err}");
        let after = git(&["rev-parse", "main"], Some(&repo)).await.unwrap();
        assert_eq!(before, after, "conflicting merge must not move the target");
    }

    #[tokio::test]
    async fn merging_an_already_landed_branch_is_a_no_op() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        git(&["branch", "feat", "main"], Some(&repo)).await.unwrap();
        let tip = git(&["rev-parse", "main"], Some(&repo)).await.unwrap();
        let result = merge_branches(&repo, "main", "feat", "PR").await.unwrap();
        assert_eq!(result.trim(), tip.trim());
    }

    #[tokio::test]
    async fn self_merge_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let err = merge_branches(&repo, "main", "main", "PR")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("itself"));
    }

    #[tokio::test]
    async fn ensure_branch_creates_once_and_reports() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        assert!(ensure_branch(&repo, "crosstrees/feature-7", "main")
            .await
            .unwrap());
        assert!(!ensure_branch(&repo, "crosstrees/feature-7", "main")
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn ref_exists_finds_branches_and_reports_missing() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        assert!(ref_exists(&repo, "main").await);
        assert!(!ref_exists(&repo, "crosstrees/feature-1").await);
        git(&["branch", "crosstrees/feature-1", "main"], Some(&repo))
            .await
            .unwrap();
        assert!(ref_exists(&repo, "crosstrees/feature-1").await);
    }

    #[tokio::test]
    async fn current_branch_reports_the_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        assert_eq!(current_branch(&repo).await.unwrap(), "main");
    }

    /// A bare repo acting as the coordinator's remote, plus two clones
    /// (the "worker" and a second writer standing in for the coordinator).
    async fn origin_setup(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let origin = dir.join("origin.git");
        git(
            &["init", "--bare", "-b", "main", origin.to_str().unwrap()],
            None,
        )
        .await
        .unwrap();
        let writer = dir.join("writer");
        git(
            &["clone", origin.to_str().unwrap(), writer.to_str().unwrap()],
            None,
        )
        .await
        .unwrap();
        git(&["config", "user.email", "test@crosstrees"], Some(&writer))
            .await
            .unwrap();
        git(&["config", "user.name", "Test"], Some(&writer))
            .await
            .unwrap();
        commit_file(&writer, "README.md", "# test repo\n").await;
        git(&["push", "origin", "main"], Some(&writer))
            .await
            .unwrap();
        let worker = dir.join("worker");
        git(
            &["clone", origin.to_str().unwrap(), worker.to_str().unwrap()],
            None,
        )
        .await
        .unwrap();
        git(
            &["config", "user.email", "worker@crosstrees"],
            Some(&worker),
        )
        .await
        .unwrap();
        git(&["config", "user.name", "Worker"], Some(&worker))
            .await
            .unwrap();
        (origin, writer, worker)
    }

    #[tokio::test]
    async fn has_origin_distinguishes_clone_from_bare_repo() {
        let dir = tempfile::tempdir().unwrap();
        let (_origin, _writer, worker) = origin_setup(dir.path()).await;
        assert!(has_origin(&worker).await.unwrap());
        let plain = test_repo(dir.path()).await;
        assert!(!has_origin(&plain).await.unwrap());
    }

    #[tokio::test]
    async fn fetch_origin_brings_remote_updates_local() {
        let dir = tempfile::tempdir().unwrap();
        let (_origin, writer, worker) = origin_setup(dir.path()).await;
        commit_file(&writer, "upstream.txt", "landed upstream\n").await;
        git(&["push", "origin", "main"], Some(&writer))
            .await
            .unwrap();
        fetch_origin(&worker).await.unwrap();
        let head = git(&["rev-parse", "origin/main"], Some(&worker))
            .await
            .unwrap();
        let tip = git(&["rev-parse", "main"], Some(&writer)).await.unwrap();
        assert_eq!(head.trim(), tip.trim());
    }

    #[tokio::test]
    async fn merge_origin_into_worktree_carries_remote_updates_in() {
        let dir = tempfile::tempdir().unwrap();
        let (_origin, writer, worker) = origin_setup(dir.path()).await;
        // Worker branches and edits one line; upstream edits another.
        git(&["checkout", "-b", "crosstrees/run-9"], Some(&worker))
            .await
            .unwrap();
        commit_file(&worker, "worker.txt", "worker work\n").await;
        commit_file(&writer, "upstream.txt", "upstream work\n").await;
        git(&["push", "origin", "main"], Some(&writer))
            .await
            .unwrap();
        fetch_origin(&worker).await.unwrap();

        merge_origin_into_worktree(&worker, "main").await.unwrap();
        assert!(worker.join("worker.txt").exists());
        assert!(worker.join("upstream.txt").exists());
        let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"], Some(&worker))
            .await
            .unwrap();
        assert_eq!(branch.trim(), "crosstrees/run-9");
    }

    #[tokio::test]
    async fn merge_origin_conflict_aborts_and_reports() {
        let dir = tempfile::tempdir().unwrap();
        let (_origin, writer, worker) = origin_setup(dir.path()).await;
        git(&["checkout", "-b", "crosstrees/run-9"], Some(&worker))
            .await
            .unwrap();
        commit_file(&worker, "shared.txt", "worker version\n").await;
        commit_file(&writer, "shared.txt", "upstream version\n").await;
        git(&["push", "origin", "main"], Some(&writer))
            .await
            .unwrap();
        fetch_origin(&worker).await.unwrap();

        let err = merge_origin_into_worktree(&worker, "main")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("conflict"));
        // The worktree is left clean: no half-merged state, worker's
        // content intact.
        let status = git(&["status", "--porcelain"], Some(&worker))
            .await
            .unwrap();
        assert!(status.trim().is_empty(), "worktree dirty: {status}");
        let content = tokio::fs::read_to_string(worker.join("shared.txt"))
            .await
            .unwrap();
        assert_eq!(content, "worker version\n");
    }

    #[tokio::test]
    async fn push_working_branch_pushes_only_run_branches() {
        let dir = tempfile::tempdir().unwrap();
        let (origin, _writer, worker) = origin_setup(dir.path()).await;
        // Feature branches and main are never pushed by a worker.
        let err = push_working_branch(&worker, "crosstrees/feature-3")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("refusing to push"));
        let err = push_working_branch(&worker, "main").await.unwrap_err();
        assert!(err.to_string().contains("refusing to push"));
        // The run branch pushes and lands on the coordinator's remote.
        commit_file(&worker, "run-work.txt", "peer work\n").await;
        git(&["checkout", "-b", "crosstrees/run-9"], Some(&worker))
            .await
            .unwrap();
        commit_file(&worker, "run-work.txt", "peer work v2\n").await;
        push_working_branch(&worker, "crosstrees/run-9")
            .await
            .unwrap();
        let remote = git(&["rev-parse", "crosstrees/run-9"], Some(&origin))
            .await
            .unwrap();
        let local = git(&["rev-parse", "crosstrees/run-9"], Some(&worker))
            .await
            .unwrap();
        assert_eq!(remote.trim(), local.trim());
    }
}
