//! Per-run workspaces (ADR 0006): every run gets its own git worktree on a
//! dedicated feature branch. The agent never touches the operator's working
//! tree or protected branches; landing is orchestrator-owned.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use thiserror::Error;

/// Failure modes for workspace lifecycle operations.
#[derive(Debug, Error)]
pub enum WorkspaceError {
    /// A git invocation failed.
    #[error("git failed: {0}")]
    Git(String),
    /// Filesystem failure outside git's control.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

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

/// A run's isolated git workspace: a worktree of the operator's repo, on a
/// freshly-created feature branch, rooted at a caller-provided directory.
///
/// Cloning is cheap (paths and strings only) and lets a node keep a
/// registered handle for [`Self::diff`] while the original drives a live run.
#[derive(Debug, Clone)]
pub struct RunWorkspace {
    repo: PathBuf,
    worktree: PathBuf,
    branch: String,
    /// The commit the feature branch started from (base for diffs).
    base_commit: String,
}

impl RunWorkspace {
    /// Create a worktree for `run_id` inside `parent_dir`, branching from
    /// the repo's current `HEAD`. The branch is named
    /// `crosstrees/run-<run_id>` (dedicated per run, per ADR 0006).
    ///
    /// Fails if the branch or worktree path already exists — callers must
    /// not reuse run ids without calling [`RunWorkspace::cleanup`] first.
    pub async fn create(
        repo: &Path,
        parent_dir: &Path,
        run_id: &str,
    ) -> Result<Self, WorkspaceError> {
        Self::create_from(repo, parent_dir, run_id, "HEAD").await
    }

    /// Create a worktree branching from an arbitrary base ref instead of
    /// `HEAD` — used by adversarial review runs (ADR 0006), which branch from
    /// the implementer's feature branch so the reviewer sees the changes
    /// under review.
    pub async fn create_from(
        repo: &Path,
        parent_dir: &Path,
        run_id: &str,
        base_ref: &str,
    ) -> Result<Self, WorkspaceError> {
        let repo = repo.canonicalize()?;
        let toplevel = git(&["rev-parse", "--show-toplevel"], Some(&repo))
            .await?
            .trim()
            .to_string();
        let repo = PathBuf::from(toplevel);
        tokio::fs::create_dir_all(parent_dir).await?;
        // Absolute paths only: git commands run with current_dir(repo), so a
        // relative worktree path would land inside the repo instead of
        // next to the app. Canonicalize the (now existing) parent.
        let parent_dir = parent_dir.canonicalize()?;

        let branch = format!("crosstrees/run-{run_id}");
        let worktree = parent_dir.join(format!("run-{run_id}"));

        let base_commit = git(&["rev-parse", base_ref], Some(&repo)).await?;
        let base_commit = base_commit.trim().to_string();

        git(
            &[
                "worktree",
                "add",
                "-b",
                &branch,
                worktree.to_str().expect("utf-8 worktree path"),
                &base_commit,
            ],
            Some(&repo),
        )
        .await?;

        Ok(Self {
            repo,
            worktree,
            branch,
            base_commit,
        })
    }

    /// The repository this worktree belongs to.
    pub fn repo(&self) -> &Path {
        &self.repo
    }

    /// Root of the worktree — the tools' sandbox root.
    pub fn path(&self) -> &Path {
        &self.worktree
    }

    /// The dedicated feature branch for this run.
    pub fn branch(&self) -> &str {
        &self.branch
    }

    /// The commit the run started from.
    pub fn base_commit(&self) -> &str {
        &self.base_commit
    }

    /// Commit all changes in the worktree (used for checkpoints between
    /// agent iterations so the diff view always has fresh material).
    /// Returns the commit message summary line; no-ops when nothing changed.
    pub async fn commit_all(&self, message: &str) -> Result<String, WorkspaceError> {
        let status = git(&["status", "--porcelain"], Some(&self.worktree)).await?;
        if status.trim().is_empty() {
            return Ok(String::new());
        }
        git(&["add", "-A"], Some(&self.worktree)).await?;
        git(&["commit", "-m", message], Some(&self.worktree)).await?;
        Ok(message.to_string())
    }

    /// The run's cumulative diff: committed work on the feature branch plus
    /// any uncommitted changes in the worktree. This is what the UI shows.
    pub async fn diff(&self) -> Result<String, WorkspaceError> {
        let mut out = String::new();
        let committed = git(&["diff", &self.base_commit, "HEAD"], Some(&self.worktree)).await?;
        if !committed.trim().is_empty() {
            out.push_str(&committed);
        }
        let dirty = git(&["diff", "HEAD"], Some(&self.worktree)).await?;
        if !dirty.trim().is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&dirty);
        }
        // Untracked files don't appear in `git diff`; include them explicitly.
        let untracked = git(
            &["ls-files", "--others", "--exclude-standard"],
            Some(&self.worktree),
        )
        .await?;
        for path in untracked.lines().filter(|l| !l.trim().is_empty()) {
            let full = self.worktree.join(path.trim());
            if let Ok(content) = tokio::fs::read_to_string(&full).await {
                out.push_str(&format!("\n--- /dev/null\n+++ b/{path}\n{content}"));
            }
        }
        Ok(out)
    }

    /// Remove the worktree, keeping the feature branch for review/landing.
    pub async fn cleanup(&self) -> Result<(), WorkspaceError> {
        git(
            &[
                "worktree",
                "remove",
                "--force",
                self.worktree.to_str().expect("utf-8"),
            ],
            Some(&self.repo),
        )
        .await?;
        Ok(())
    }

    /// Remove the worktree **and** delete the feature branch (abandoned runs).
    pub async fn cleanup_with_branch(&self) -> Result<(), WorkspaceError> {
        self.cleanup().await?;
        git(&["branch", "-D", &self.branch], Some(&self.repo)).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Create a throwaway git repo with one commit. Returns (dir, repo path).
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

    #[tokio::test]
    async fn create_worktree_on_dedicated_branch() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let worktrees = dir.path().join("worktrees");

        let ws = RunWorkspace::create(&repo, &worktrees, "42").await.unwrap();
        assert_eq!(ws.branch(), "crosstrees/run-42");
        assert!(ws.path().join("README.md").exists());
        // The operator's repo is untouched: still on main, clean tree.
        let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"], Some(&repo))
            .await
            .unwrap();
        assert_eq!(branch.trim(), "main");
        ws.cleanup().await.unwrap();
    }

    #[tokio::test]
    async fn diff_captures_committed_and_dirty_and_untracked() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let ws = RunWorkspace::create(&repo, &dir.path().join("wt"), "7")
            .await
            .unwrap();

        // Committed change.
        tokio::fs::write(ws.path().join("a.txt"), "committed change\n")
            .await
            .unwrap();
        ws.commit_all("add a.txt").await.unwrap();
        // Dirty change.
        tokio::fs::write(ws.path().join("b.txt"), "dirty change\n")
            .await
            .unwrap();

        let diff = ws.diff().await.unwrap();
        assert!(diff.contains("committed change"), "{diff}");
        assert!(diff.contains("dirty change"), "{diff}");
        assert!(diff.contains("+++ b/a.txt"), "{diff}");
        ws.cleanup().await.unwrap();
    }

    #[tokio::test]
    async fn commit_all_noops_when_clean() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let ws = RunWorkspace::create(&repo, &dir.path().join("wt"), "8")
            .await
            .unwrap();
        let out = ws.commit_all("nothing").await.unwrap();
        assert!(out.is_empty());
        ws.cleanup().await.unwrap();
    }

    #[tokio::test]
    async fn cleanup_keeps_branch_cleanup_with_branch_removes_it() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;

        let ws = RunWorkspace::create(&repo, &dir.path().join("wt"), "9")
            .await
            .unwrap();
        ws.cleanup().await.unwrap();
        let branches = git(&["branch", "--list"], Some(&repo)).await.unwrap();
        assert!(branches.contains("crosstrees/run-9"), "{branches}");

        let ws2 = RunWorkspace::create(&repo, &dir.path().join("wt"), "10")
            .await
            .unwrap();
        ws2.cleanup_with_branch().await.unwrap();
        let branches = git(&["branch", "--list"], Some(&repo)).await.unwrap();
        assert!(!branches.contains("run-10"), "{branches}");
    }

    #[tokio::test]
    async fn relative_parent_dir_yields_absolute_worktree_outside_repo() {
        // Regression: a relative parent used to be handed to `git worktree
        // add`, which runs with current_dir(repo) — the worktree landed
        // inside the operator's repo while tools looked for it relative to
        // the process cwd. The returned path must be absolute and real.
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;

        // A relative parent, resolved against the test process cwd (use
        // target/ so nothing pollutes the source tree).
        let rel_parent = std::path::PathBuf::from("target/ct-relative-ws-test");
        let ws = RunWorkspace::create(&repo, &rel_parent, "rel-1")
            .await
            .unwrap();

        assert!(ws.path().is_absolute(), "worktree path must be absolute");
        assert!(ws.path().exists(), "worktree must exist at its path");
        assert!(ws.path().join("README.md").exists());
        assert!(
            !ws.path().starts_with(&repo),
            "worktree must not live inside the repo"
        );
        assert_eq!(
            ws.path().parent().unwrap(),
            rel_parent.canonicalize().unwrap()
        );

        ws.cleanup_with_branch().await.unwrap();
        let _ = tokio::fs::remove_dir_all(&rel_parent).await;
    }

    #[tokio::test]
    async fn duplicate_run_id_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let ws = RunWorkspace::create(&repo, &dir.path().join("wt"), "11")
            .await
            .unwrap();
        let err = RunWorkspace::create(&repo, &dir.path().join("wt"), "11")
            .await
            .unwrap_err();
        assert!(matches!(err, WorkspaceError::Git(_)), "{err:?}");
        ws.cleanup().await.unwrap();
    }
}
