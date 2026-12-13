use std::cmp;
use std::env;
use std::fs;
use std::fs::File;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::UNIX_EPOCH;

use crate::arc_error;
use crate::arc_error::ArcResult;
use crate::repo::git::GitDirs;
use crate::repo::git::resolve_gitfile;
use crate::repo::repo::DiffTool;
use crate::util::notify_pair::NotifyRx;

/// Opaque fingerprint of repository VCS metadata (HEAD, commits, refs, bookmarks).
///
/// Changes whenever commits, branches, bookmarks, or the checked-out parent
/// change, while remaining stable across working-copy file edits and
/// read-only `git`/`sl` queries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RepoStamp(u128);

/// Discovered VCS metadata directories for a repository.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum RepoMeta {
    Sl {
        /// Working-copy Sapling metadata dir (`.sl` or `.git/sl`).
        sl_dir: PathBuf,
        /// Sapling store dir (`store/tip`, `store/metalog/roots/log`).
        store_dir: PathBuf,
        /// Backing git metadata dirs when Sapling runs on top of a Git repo.
        git: Option<GitDirs>,
    },
    Git(GitDirs),
}

impl RepoMeta {
    /// Discover repository metadata starting from the current working directory.
    pub(crate) fn discover() -> Option<RepoMeta> {
        let dir = env::current_dir().ok()?;
        RepoMeta::discover_in(&dir).ok()
    }

    /// Discover repository metadata starting from `start`, walking up ancestors.
    ///
    /// Sapling is preferred when `.sl` or `.git/sl` (or a worktree's common `sl`)
    /// exists; otherwise plain Git is selected.
    pub(crate) fn discover_in(start: &Path) -> ArcResult<RepoMeta> {
        for dir in start.ancestors() {
            let dot_sl = dir.join(".sl");
            if dot_sl.is_dir() {
                let store_dir = resolve_sl_store_dir(&dot_sl, None);
                return Ok(RepoMeta::Sl {
                    sl_dir: dot_sl,
                    store_dir,
                    git: None,
                });
            }
            let dot_git = dir.join(".git");
            if dot_git.is_dir() {
                let git = GitDirs {
                    git_dir: dot_git.clone(),
                    common_dir: dot_git.clone(),
                };
                let sl_dir = dot_git.join("sl");
                if sl_dir.is_dir() {
                    let store_dir = resolve_sl_store_dir(&sl_dir, None);
                    return Ok(RepoMeta::Sl {
                        sl_dir,
                        store_dir,
                        git: Some(git),
                    });
                }
                return Ok(RepoMeta::Git(git));
            }
            if dot_git.is_file() {
                let git = resolve_gitfile(&dot_git)?;
                let worktree_sl = git.git_dir.join("sl");
                let common_sl = git.common_dir.join("sl");
                if worktree_sl.is_dir() {
                    let store_dir = resolve_sl_store_dir(&worktree_sl, Some(&common_sl));
                    return Ok(RepoMeta::Sl {
                        sl_dir: worktree_sl,
                        store_dir,
                        git: Some(git),
                    });
                }
                if common_sl.is_dir() {
                    let store_dir = resolve_sl_store_dir(&common_sl, None);
                    return Ok(RepoMeta::Sl {
                        sl_dir: common_sl,
                        store_dir,
                        git: Some(git),
                    });
                }
                return Ok(RepoMeta::Git(git));
            }
        }
        Err(arc_error!("not an sl or git repository"))
    }

    pub(crate) fn tool(&self) -> DiffTool {
        match self {
            RepoMeta::Sl { .. } => DiffTool::Sl,
            RepoMeta::Git(_) => DiffTool::Git,
        }
    }

    /// Compute the current metadata stamp, or `None` if no known VCS metadata
    /// files could be read (signaling callers to fall back to interval polling).
    pub(crate) fn read_stamp(&self) -> Option<RepoStamp> {
        let mut hasher = Fnv1a128::new();
        let mut observed = false;
        match self {
            RepoMeta::Sl {
                sl_dir,
                store_dir,
                git,
            } => {
                // First 40 bytes of `dirstate` are the raw `(p1, p2)` parent hashes;
                // ignoring trailing bytes avoids false positives from cache updates.
                if let Some(parents) = read_prefix(&sl_dir.join("dirstate"), 40) {
                    hasher.write_field(b"sl.dirstate", &parents);
                    observed = true;
                }
                if let Ok(bytes) = fs::read(sl_dir.join("checkoutidentifier")) {
                    hasher.write_field(b"sl.checkoutid", &bytes);
                    observed = true;
                }
                if let Ok(bytes) = fs::read(store_dir.join("tip")) {
                    hasher.write_field(b"sl.tip", &bytes);
                    observed = true;
                }
                // `metalog/roots/log` is append-only and advances on commits, amends,
                // rebases, bookmarks, hides, pulls, and pushes, but not read-only queries.
                let roots_log = store_dir.join("metalog").join("roots").join("log");
                if let Some((len, tail)) = read_len_and_tail(&roots_log, 64) {
                    hasher.write_field(b"sl.metalog.len", &len.to_le_bytes());
                    hasher.write_field(b"sl.metalog.tail", &tail);
                    observed = true;
                }
                if let Some(git_dirs) = git {
                    observed |= hash_git_dirs(git_dirs, &mut hasher);
                }
            }
            RepoMeta::Git(git_dirs) => {
                observed |= hash_git_dirs(git_dirs, &mut hasher);
            }
        }
        if observed {
            Some(RepoStamp(hasher.finish()))
        } else {
            None
        }
    }
}

/// Resolve a Sapling `store` directory, following `sharedpath` when present.
fn resolve_sl_store_dir(sl_dir: &Path, fallback_sl_dir: Option<&Path>) -> PathBuf {
    if let Ok(shared) = fs::read_to_string(sl_dir.join("sharedpath")) {
        let trimmed = shared.trim();
        if !trimmed.is_empty() {
            let candidate = PathBuf::from(trimmed).join("store");
            if candidate.is_dir() {
                return candidate;
            }
        }
    }
    let local = sl_dir.join("store");
    if local.is_dir() {
        return local;
    }
    if let Some(fallback) = fallback_sl_dir {
        let common = fallback.join("store");
        if common.is_dir() {
            return common;
        }
    }
    local
}

/// Feed Git `HEAD`, its resolved ref, `packed-refs`, and `refs/` into `hasher`.
fn hash_git_dirs(dirs: &GitDirs, hasher: &mut Fnv1a128) -> bool {
    let mut observed = false;
    if let Ok(head) = fs::read(dirs.git_dir.join("HEAD")) {
        hasher.write_field(b"git.HEAD", &head);
        observed = true;
        if let Ok(text) = std::str::from_utf8(&head) {
            if let Some(ref_name) = text.trim().strip_prefix("ref:") {
                let ref_name = ref_name.trim();
                for base in [&dirs.git_dir, &dirs.common_dir] {
                    if let Ok(target) = fs::read(base.join(ref_name)) {
                        hasher.write_field(b"git.HEAD.ref", &target);
                        break;
                    }
                }
            }
        }
    }
    let packed = dirs.common_dir.join("packed-refs");
    if let Ok(meta) = fs::metadata(&packed) {
        observed = true;
        hash_file_meta(b"git.packed-refs", &meta, hasher);
        if meta.len() <= 64 * 1024 {
            if let Ok(bytes) = fs::read(&packed) {
                hasher.write_field(b"git.packed-refs.body", &bytes);
            }
        }
    }
    let refs_dir = dirs.common_dir.join("refs");
    if refs_dir.is_dir() {
        let mut remaining = 2048;
        hash_refs_tree(&refs_dir, Path::new(""), &mut remaining, hasher);
        observed = true;
    }
    observed
}

/// Deterministically hash ref files under `dir`, stopping after `remaining` files.
fn hash_refs_tree(dir: &Path, rel_prefix: &Path, remaining: &mut usize, hasher: &mut Fnv1a128) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut names: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|entry| entry.file_name().into()))
        .collect();
    names.sort();
    for name in names {
        if *remaining == 0 {
            hasher.write_field(b"git.refs.truncated", b"1");
            return;
        }
        let full = dir.join(&name);
        let rel = rel_prefix.join(&name);
        let Ok(meta) = fs::symlink_metadata(&full) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            hash_file_meta(rel.to_string_lossy().as_bytes(), &meta, hasher);
            hash_refs_tree(&full, &rel, remaining, hasher);
        } else if meta.is_file() {
            *remaining -= 1;
            let key = rel.to_string_lossy();
            hasher.write_field(b"git.ref.path", key.as_bytes());
            if meta.len() <= 256 {
                if let Ok(bytes) = fs::read(&full) {
                    hasher.write_field(b"git.ref.val", &bytes);
                    continue;
                }
            }
            hash_file_meta(b"git.ref.meta", &meta, hasher);
        }
    }
}

/// Feed a file's byte length and modification timestamp into `hasher`.
fn hash_file_meta(tag: &[u8], meta: &fs::Metadata, hasher: &mut Fnv1a128) {
    hasher.write_field(tag, &meta.len().to_le_bytes());
    if let Ok(modified) = meta.modified() {
        if let Ok(dur) = modified.duration_since(UNIX_EPOCH) {
            hasher.write_field(b"mtime", &dur.as_nanos().to_le_bytes());
        }
    }
}

/// Read up to `max_bytes` from the start of `path`.
fn read_prefix(path: &Path, max_bytes: usize) -> Option<Vec<u8>> {
    let mut file = File::open(path).ok()?;
    let mut buf = vec![0u8; max_bytes];
    let n = file.read(&mut buf).ok()?;
    buf.truncate(n);
    Some(buf)
}

/// Read a file's total length and up to `tail_bytes` from the end of `path`.
fn read_len_and_tail(path: &Path, tail_bytes: u64) -> Option<(u64, Vec<u8>)> {
    let mut file = File::open(path).ok()?;
    let len = file.seek(SeekFrom::End(0)).ok()?;
    let start = len.saturating_sub(tail_bytes);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut tail = Vec::with_capacity((len - start) as usize);
    file.read_to_end(&mut tail).ok()?;
    Some((len, tail))
}

/// 128-bit FNV-1a hasher for lightweight, allocation-free metadata stamps.
struct Fnv1a128(u128);

impl Fnv1a128 {
    fn new() -> Fnv1a128 {
        Fnv1a128(0x6c62_272e_07bb_0142_62b8_2175_6295_c58d)
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
        for &b in bytes {
            self.0 ^= u128::from(b);
            self.0 = self.0.wrapping_mul(PRIME);
        }
    }

    fn write_field(&mut self, tag: &[u8], value: &[u8]) {
        self.write_bytes(&(tag.len() as u64).to_le_bytes());
        self.write_bytes(tag);
        self.write_bytes(&(value.len() as u64).to_le_bytes());
        self.write_bytes(value);
    }

    fn finish(self) -> u128 {
        self.0
    }
}

/// Result of waiting for VCS metadata to change.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VcsWaitOutcome {
    /// Metadata stamp changed (or fallback interval elapsed); caller should re-run.
    Changed,
    /// Caller's wake signal fired.
    Woken,
}

/// Wait until `meta`'s stamp differs from `baseline`, or until `wake` fires.
///
/// Falls back to waiting `interval` when `meta` or `baseline` is `None`.
pub(crate) async fn wait_for_vcs_change(
    meta: Option<&RepoMeta>,
    baseline: Option<RepoStamp>,
    interval: Duration,
    wake: &NotifyRx,
) -> VcsWaitOutcome {
    let (Some(meta), Some(baseline)) = (meta, baseline) else {
        tokio::select! {
            () = tokio::time::sleep(interval) => return VcsWaitOutcome::Changed,
            () = wake.notified() => return VcsWaitOutcome::Woken,
        }
    };
    let check_every = cmp::min(interval, Duration::from_millis(250));
    loop {
        if meta.read_stamp() != Some(baseline) {
            return VcsWaitOutcome::Changed;
        }
        tokio::select! {
            () = tokio::time::sleep(check_every) => {}
            () = wake.notified() => return VcsWaitOutcome::Woken,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::repo::stamp::RepoMeta;
    use crate::repo::stamp::VcsWaitOutcome;
    use crate::repo::stamp::wait_for_vcs_change;
    use crate::repo::test_support::TestRepo;
    use crate::util::notify_pair::NotifyTx;

    #[test]
    fn test_git_stamp_ignores_worktree_edits_and_detects_commits_and_branches() {
        let repo = TestRepo::prepare(false);
        repo.ok("git", &["-c", "init.defaultBranch=master", "init", "-q"]);
        repo.write("a.txt", "one\n");
        repo.ok("git", &["add", "a.txt"]);
        repo.ok("git", &["commit", "-q", "-m", "c1"]);

        let meta = RepoMeta::discover_in(repo.path()).unwrap();
        let s1 = meta.read_stamp().unwrap();

        // Working-copy edits, untracked files, and read-only queries keep the stamp stable.
        repo.write("a.txt", "two\n");
        repo.write("untracked.txt", "x\n");
        repo.ok("git", &["status"]);
        repo.ok("git", &["show", "HEAD"]);
        assert_eq!(Some(s1), meta.read_stamp());

        // Committing advances HEAD / branch ref -> stamp changes.
        repo.ok("git", &["add", "a.txt"]);
        repo.ok("git", &["commit", "-q", "-m", "c2"]);
        let s2 = meta.read_stamp().unwrap();
        assert_ne!(s1, s2);

        // Creating another branch -> stamp changes.
        repo.ok("git", &["branch", "other", "HEAD^"]);
        let s3 = meta.read_stamp().unwrap();
        assert_ne!(s2, s3);

        // Amending -> stamp changes.
        repo.ok("git", &["commit", "-q", "--amend", "-m", "c2 amended"]);
        let s4 = meta.read_stamp().unwrap();
        assert_ne!(s3, s4);
    }

    #[test]
    fn test_sl_stamp_ignores_worktree_edits_and_detects_vcs_mutations() {
        let repo = TestRepo::init_sl();
        repo.write("a.txt", "one\n");
        repo.sl_commit("c1");

        let meta = RepoMeta::discover_in(repo.path()).unwrap();
        let s1 = meta.read_stamp().unwrap();

        // Working-copy edits, untracked files, and read-only queries keep the stamp stable.
        repo.write("a.txt", "two\n");
        repo.write("untracked.txt", "x\n");
        repo.ok("sl", &["status"]);
        repo.ok("sl", &["log", "-r", ".", "--patch"]);
        repo.ok("sl", &["smartlog"]);
        assert_eq!(Some(s1), meta.read_stamp());

        // Amend changes the stamp.
        repo.ok("sl", &["amend"]);
        let s2 = meta.read_stamp().unwrap();
        assert_ne!(s1, s2);

        // New commit changes the stamp.
        repo.write("a.txt", "three\n");
        repo.sl_commit("c2");
        let s3 = meta.read_stamp().unwrap();
        assert_ne!(s2, s3);

        // Moving `.` with `sl prev` changes the stamp.
        repo.ok("sl", &["prev"]);
        let s4 = meta.read_stamp().unwrap();
        assert_ne!(s3, s4);

        // Bookmark change updates metalog -> stamp changes.
        repo.ok("sl", &["bookmark", "my-bm"]);
        let s5 = meta.read_stamp().unwrap();
        assert_ne!(s4, s5);
    }

    #[test]
    fn test_sl_on_git_stamp_detects_sl_and_git_mutations() {
        let repo = TestRepo::prepare(true);
        repo.ok("git", &["-c", "init.defaultBranch=master", "init", "-q"]);
        repo.write("a.txt", "one\n");
        repo.sl_commit("c1");
        // Let Sapling finish its one-time initial git-to-sl ref import.
        repo.ok("sl", &["smartlog"]);

        let meta = RepoMeta::discover_in(repo.path()).unwrap();
        let s1 = meta.read_stamp().unwrap();

        // Working-copy edit and read-only sl/git queries keep the stamp stable.
        repo.write("a.txt", "two\n");
        repo.ok("sl", &["status"]);
        repo.ok("sl", &["log", "-r", ".", "--patch"]);
        repo.ok("sl", &["smartlog"]);
        assert_eq!(Some(s1), meta.read_stamp());

        // `sl amend` changes the stamp, and follow-up read-only queries keep it stable.
        repo.ok("sl", &["amend"]);
        let s2 = meta.read_stamp().unwrap();
        assert_ne!(s1, s2);
        repo.ok("sl", &["smartlog"]);
        repo.ok("sl", &["status"]);
        assert_eq!(Some(s2), meta.read_stamp());

        // A direct `git commit` also changes the stamp.
        repo.write("a.txt", "three\n");
        repo.ok("git", &["add", "a.txt"]);
        repo.ok("git", &["commit", "-q", "-m", "c2"]);
        let s3 = meta.read_stamp().unwrap();
        assert_ne!(s2, s3);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_wait_for_vcs_change_wakes_on_notify_and_on_commit() {
        let repo = TestRepo::prepare(false);
        repo.ok("git", &["-c", "init.defaultBranch=master", "init", "-q"]);
        repo.write("a.txt", "one\n");
        repo.ok("git", &["add", "a.txt"]);
        repo.ok("git", &["commit", "-q", "-m", "c1"]);

        let meta = RepoMeta::discover_in(repo.path()).unwrap();
        let baseline = meta.read_stamp().unwrap();

        // Explicit wake returns Woken without waiting for the long interval.
        let (tx, rx) = NotifyTx::pair();
        let waiter = wait_for_vcs_change(Some(&meta), Some(baseline), Duration::from_secs(60), &rx);
        let notifier = async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            tx.notify_one();
        };
        let (outcome, ()) = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(waiter, notifier)
        })
        .await
        .unwrap();
        assert_eq!(VcsWaitOutcome::Woken, outcome);

        // Mutating VCS metadata returns Changed immediately on the next check.
        repo.write("a.txt", "two\n");
        repo.ok("git", &["add", "a.txt"]);
        repo.ok("git", &["commit", "-q", "-m", "c2"]);
        let outcome = tokio::time::timeout(
            Duration::from_secs(2),
            wait_for_vcs_change(Some(&meta), Some(baseline), Duration::from_secs(60), &rx),
        )
        .await
        .unwrap();
        assert_eq!(VcsWaitOutcome::Changed, outcome);

        // Missing metadata falls back to waiting `interval`.
        let outcome = tokio::time::timeout(
            Duration::from_secs(2),
            wait_for_vcs_change(None, None, Duration::from_millis(20), &rx),
        )
        .await
        .unwrap();
        assert_eq!(VcsWaitOutcome::Changed, outcome);
    }
}
