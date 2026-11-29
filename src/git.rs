use crate::{now, state::Binding};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub fn bytes(root: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    git_output(root, args, None)
}

fn git_output(root: &str, args: &[&str], input: Option<String>) -> Result<Vec<u8>, String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0");
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_PREFIX",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    ] {
        command.env_remove(key);
    }
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .spawn()
        .map_err(|e| format!("Cannot run Git: {e}"))?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let writer = input.map(|input| {
        let mut stdin = child.stdin.take().unwrap();
        thread::spawn(move || stdin.write_all(input.as_bytes()))
    });
    let out = thread::spawn(move || {
        let mut b = Vec::new();
        stdout
            .take(16 * 1024 * 1024 + 1)
            .read_to_end(&mut b)
            .map(|_| b)
    });
    let err = thread::spawn(move || {
        let mut b = Vec::new();
        stderr.take(65536).read_to_end(&mut b).map(|_| b)
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(s) => break s,
            None if started.elapsed() > Duration::from_secs(5) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(
                    "Git exceeded the 5-second limit; retry sync or use a smaller history batch"
                        .into(),
                );
            }
            None => thread::sleep(Duration::from_millis(5)),
        }
    };
    let stdout = out
        .join()
        .map_err(|_| "Git reader failed")?
        .map_err(|e| e.to_string())?;
    let stderr = err
        .join()
        .map_err(|_| "Git reader failed")?
        .map_err(|e| e.to_string())?;
    if stdout.len() > 16 * 1024 * 1024 {
        return Err("Git statistics exceeded the 16 MiB limit".into());
    }
    if !status.success() {
        return Err(format!(
            "Git failed: {}",
            String::from_utf8_lossy(&stderr).trim()
        ));
    }
    if let Some(writer) = writer {
        writer
            .join()
            .map_err(|_| "Git input writer failed")?
            .map_err(|e| e.to_string())?;
    }
    Ok(stdout)
}
pub fn run(root: &str, args: &[&str]) -> Result<String, String> {
    String::from_utf8(bytes(root, args)?)
        .map(|s| s.trim().into())
        .map_err(|_| "Invalid UTF-8 from Git".into())
}
pub fn root(path: &str) -> Result<String, String> {
    run(path, &["rev-parse", "--show-toplevel"])
}
pub fn common(root: &str) -> Result<String, String> {
    let path = run(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    fs::canonicalize(path)
        .map_err(|e| e.to_string())?
        .to_str()
        .map(str::to_string)
        .ok_or("Git path must be UTF-8".into())
}
pub fn oid_or_empty(s: &str) -> bool {
    s.is_empty() || ((s.len() == 40 || s.len() == 64) && s.bytes().all(|b| b.is_ascii_hexdigit()))
}
pub fn head(root: &str) -> Result<String, String> {
    match run(root, &["rev-parse", "--verify", "HEAD^{commit}"]) {
        Ok(h) => Ok(h),
        Err(e) => {
            let branch = run(root, &["symbolic-ref", "-q", "HEAD"])?;
            if run(root, &["show-ref", "--verify", &branch]).is_err() {
                Ok(String::new())
            } else {
                Err(e)
            }
        }
    }
}
pub fn tip(root: &str) -> Result<(String, Option<String>), String> {
    let Ok(tip) = run(
        root,
        &["rev-list", "--max-count=1", "--parents", "HEAD", "--"],
    ) else {
        // The normal head lookup handles an unborn branch or a missing checkout.
        return Ok((head(root)?, None));
    };
    let mut fields = tip.split_whitespace();
    let id = fields.next().ok_or("Missing checkout commit")?;
    // An empty parent denotes a root commit. A merge still needs a full range scan.
    let parent = fields.next().unwrap_or("");
    let direct_parent = fields.next().is_none().then(|| parent.to_owned());
    Ok((id.to_owned(), direct_parent))
}

pub const DETACHED_HEAD: &str = "HEAD";

#[derive(Clone)]
pub struct BranchTips {
    pub refs: BTreeMap<String, String>,
    pub current: Option<String>,
    pub parent: Option<String>,
}

pub fn branch_tips(root: &str) -> Result<BranchTips, String> {
    let rows = run(
        root,
        &[
            "for-each-ref",
            "--format=%(refname)%09%(objectname)%09%(if)%(HEAD)%(then)current%(else)other%(end)",
            "refs/heads/",
        ],
    )?;
    let mut refs = BTreeMap::new();
    let mut current = None;
    let (head, parent) = tip(root)?;
    for row in rows.lines() {
        let mut fields = row.split('\t');
        let name = fields.next().ok_or("Missing branch name")?;
        let id = fields
            .next()
            .filter(|id| !id.is_empty() && oid_or_empty(id))
            .ok_or("Invalid branch tip")?;
        if fields.next() == Some("current") {
            current = Some(name.into());
        }
        refs.insert(name.to_owned(), id.to_owned());
    }
    // Include work committed with a detached HEAD without scanning other worktrees.
    if current.is_none() && !head.is_empty() {
        refs.insert(DETACHED_HEAD.into(), head.clone());
        current = Some(DETACHED_HEAD.into());
    }
    // A concurrent commit may have changed HEAD between the two queries.
    let parent = parent.filter(|_| current.as_ref().and_then(|name| refs.get(name)) == Some(&head));
    Ok(BranchTips {
        refs,
        current,
        parent,
    })
}

pub fn revisions(root: &str, args: &[&str], input: String) -> Result<String, String> {
    String::from_utf8(git_output(root, args, Some(input))?)
        .map_err(|_| "Invalid Git history output".into())
}

pub fn binding(path: &str) -> Result<Binding, String> {
    let root = root(path)?;
    let common = common(&root)?;
    let tips = branch_tips(&root)?;
    let head = tips
        .current
        .and_then(|name| tips.refs.get(&name).cloned())
        .unwrap_or_default();
    Ok(Binding {
        root,
        common,
        baseline: head.clone(),
        head,
        since: now(),
        branches: Some(tips.refs),
    })
}
pub fn exclude_local(root: &str) -> Result<(), String> {
    let path = PathBuf::from(run(
        root,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "info/exclude",
        ],
    )?);
    if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("Refusing a symlinked Git exclude file".into());
    }
    let mut text = match fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    if !text.lines().any(|l| l == "/.devagatchi.local*") {
        text.push_str("\n# Devagatchi private state\n/.devagatchi.local*\n");
        fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        fs::write(path, text).map_err(|e| e.to_string())?;
    }
    Ok(())
}
pub fn excluded(path: &str, custom: &[String]) -> bool {
    let name = Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    path.split('/').any(|s| {
        matches!(
            s,
            "node_modules" | "vendor" | "target" | "dist" | "build" | ".git"
        )
    }) || name.starts_with(".devagatchi.local")
        || matches!(
            name,
            "Cargo.lock"
                | "package-lock.json"
                | "yarn.lock"
                | "pnpm-lock.yaml"
                | "poetry.lock"
                | "uv.lock"
                | "Gemfile.lock"
                | "go.sum"
        )
        || name.ends_with(".min.js")
        || name.ends_with(".min.css")
        || name.ends_with(".map")
        || custom.iter().any(|p| {
            path == p
                || path
                    .strip_prefix(p.trim_end_matches('/'))
                    .is_some_and(|suffix| suffix.starts_with('/'))
        })
}
pub type CommitStats = (u64, u64, u64, u64);
const STATS_BATCH: usize = 64;

pub fn stats(root: &str, ids: &[&str], custom: &[String]) -> Result<Vec<CommitStats>, String> {
    if ids.iter().any(|id| id.is_empty() || !oid_or_empty(id)) {
        return Err("Invalid commit ID".into());
    }
    let mut stats = Vec::with_capacity(ids.len());
    for batch in ids.chunks(STATS_BATCH) {
        match batch_stats(root, batch, custom) {
            Ok(batch) => stats.extend(batch),
            // Preserve per-commit output/time limits if a combined request is too large,
            // and retain compatibility if Git doesn't support the combined output.
            Err(_) => {
                for id in batch {
                    stats.push(single_stats(root, id, custom)?);
                }
            }
        }
    }
    Ok(stats)
}

fn batch_stats(root: &str, ids: &[&str], custom: &[String]) -> Result<Vec<CommitStats>, String> {
    // --raw provides change types and paths, while --numstat provides line counts.
    // Neither output includes file contents, patches, or commit messages.
    let mut args = vec![
        "log",
        "--no-walk=unsorted",
        "--root",
        "--diff-merges=off",
        "-r",
        "-M",
        "-l1000",
        "--ignore-all-space",
        "--no-ext-diff",
        "--no-textconv",
        "--no-show-signature",
        "--no-notes",
        "--no-color",
        "--raw",
        "--numstat",
        "-z",
        "--format=%x00%H %ct%x00",
    ];
    args.extend_from_slice(ids);
    args.push("--");
    let raw = bytes(root, &args)?;
    let mut fields = raw.split(|b| *b == 0).peekable();
    let mut stats = Vec::with_capacity(ids.len());
    for id in ids {
        if fields.next() != Some(&[][..]) {
            return Err("Missing Git statistics separator".into());
        }
        let header = fields.next().ok_or("Missing commit metadata")?;
        let timestamp = std::str::from_utf8(header)
            .ok()
            .and_then(|header| header.split_once(' '))
            .filter(|(oid, _)| oid == id)
            .and_then(|(_, timestamp)| timestamp.parse().ok())
            .ok_or("Invalid commit metadata")?;
        if fields.next() != Some(&[][..]) {
            return Err("Invalid Git statistics separator".into());
        }
        let mut added_paths = HashSet::new();
        while let Some(row) = fields.next_if(|row| row.starts_with(b":") || row.starts_with(b"\n:"))
        {
            let status = row
                .rsplit(|b| *b == b' ')
                .next()
                .ok_or("Missing file status")?;
            let path = next_path(&mut fields)?;
            match status.first() {
                Some(b'A') => {
                    added_paths.insert(path);
                }
                Some(b'R' | b'C') => {
                    next_path(&mut fields)?;
                }
                Some(b'D' | b'M' | b'T') => {}
                _ => return Err("Invalid file status".into()),
            }
        }
        let (added, deleted, files) =
            parse_numstat(&mut fields, custom, |p| added_paths.contains(p))?;
        stats.push((added, deleted, files, timestamp));
    }
    if fields.any(|row| !row.is_empty()) {
        return Err("Unexpected Git statistics".into());
    }
    Ok(stats)
}

fn single_stats(root: &str, id: &str, custom: &[String]) -> Result<CommitStats, String> {
    // Read timestamp and parent IDs together; never request commit messages.
    let metadata = run(
        root,
        &[
            "show",
            "-s",
            "--no-notes",
            "--no-show-signature",
            "--format=%ct %P",
            id,
        ],
    )?;
    let fields: Vec<_> = metadata.split_whitespace().collect();
    let timestamp = fields
        .first()
        .ok_or("Missing timestamp")?
        .parse::<u64>()
        .map_err(|_| "Invalid commit timestamp")?;
    // Merge changes do not add lines or files; ancestor commits are handled separately.
    if fields.len() > 2 {
        return Ok((0, 0, 0, timestamp));
    }
    let raw = bytes(
        root,
        &[
            "diff-tree",
            "--root",
            "--no-commit-id",
            "-r",
            "-M",
            "-l1000",
            "--ignore-all-space",
            "--no-ext-diff",
            "--no-textconv",
            "--numstat",
            "-z",
            id,
        ],
    )?;
    let (added, deleted, _) =
        parse_numstat(&mut raw.split(|b| *b == 0).peekable(), custom, |_| false)?;
    let new_raw = bytes(
        root,
        &[
            "diff-tree",
            "--root",
            "--no-commit-id",
            "-r",
            "-M",
            "-l1000",
            "--ignore-all-space",
            "--no-ext-diff",
            "--no-textconv",
            "--numstat",
            "--diff-filter=A",
            "-z",
            id,
        ],
    )?;
    let (_, _, files) =
        parse_numstat(&mut new_raw.split(|b| *b == 0).peekable(), custom, |_| true)?;
    Ok((added, deleted, files, timestamp))
}
fn next_path<'a>(fields: &mut impl Iterator<Item = &'a [u8]>) -> Result<&'a [u8], String> {
    fields
        .next()
        .filter(|path| !path.is_empty())
        .ok_or("Missing Git path".into())
}
fn parse_numstat<'a>(
    fields: &mut std::iter::Peekable<impl Iterator<Item = &'a [u8]>>,
    custom: &[String],
    is_new: impl Fn(&[u8]) -> bool,
) -> Result<(u64, u64, u64), String> {
    let (mut a, mut d, mut files) = (0u64, 0u64, 0u64);
    while let Some(row) = fields.next_if(|row| !row.is_empty()) {
        let mut parts = row.splitn(3, |b| *b == b'\t');
        let add = parts.next().ok_or("Missing additions")?;
        let del = parts.next().ok_or("Missing deletions")?;
        let path = parts.next().ok_or("Missing path")?;
        let excluded_path = |p| excluded(&String::from_utf8_lossy(p), custom);
        let excluded = if path.is_empty() {
            let old = next_path(fields)?;
            let new = next_path(fields)?;
            excluded_path(old) || excluded_path(new)
        } else {
            excluded_path(path)
        };
        if add == b"-" || del == b"-" || excluded {
            continue;
        }
        let number = |b: &[u8]| -> Result<u64, String> {
            std::str::from_utf8(b)
                .map_err(|_| "Invalid diff count")?
                .parse()
                .map_err(|_| "Invalid diff count".into())
        };
        a = a.checked_add(number(add)?).ok_or("Too many additions")?;
        d = d.checked_add(number(del)?).ok_or("Too many deletions")?;
        if !path.is_empty() && is_new(path) {
            files += 1;
        }
    }
    Ok((a, d, files))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stats_are_nul_safe() {
        let parse = |raw: &[u8], new| {
            parse_numstat(&mut raw.split(|b| *b == 0).peekable(), &[], |_| new).unwrap()
        };
        assert_eq!(
            parse(b"2\t3\tfile\nwith\ttabs\0-\t-\tbinary\0", false),
            (2, 3, 0)
        );
        assert_eq!(parse(b"1\t0\t\0old\0new\0", true), (1, 0, 0));
        assert_eq!(
            parse(b"0\t0\tempty\0-\t-\tbinary\x0010\t0\tCargo.lock\0", true),
            (0, 0, 1)
        );
    }
}
