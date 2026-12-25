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
    async fn current_branch_reports_the_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        assert_eq!(current_branch(&repo).await.unwrap(), "main");
    }
}
