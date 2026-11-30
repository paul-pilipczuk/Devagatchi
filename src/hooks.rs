use crate::git;
use std::{
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
const HEADER: &str =
    "#!/bin/sh\n# Devagatchi managed hook v1\n# Pet errors must never reject Git operations.\n";
const NAMES: [&str; 4] = ["post-commit", "post-merge", "post-rewrite", "pre-push"];
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}
fn suffix(name: &str) -> String {
    let action = match name {
        "post-commit" | "post-merge" => "commit",
        "post-rewrite" => "rewrite",
        "pre-push" => "push",
        _ => unreachable!("unknown managed hook"),
    };
    format!(" hook {action} \"$@\" || :\n")
}
fn script(name: &str) -> Result<String, String> {
    let exe = env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|e| e.to_string())?;
    let exe = exe.to_str().ok_or("Executable path must be UTF-8")?;
    Ok(format!("{HEADER}{}{}", quote(exe), suffix(name)))
}

fn owned(name: &str, contents: &str) -> bool {
    let Some(quoted) = contents
        .strip_prefix(HEADER)
        .and_then(|s| s.strip_suffix(&suffix(name)))
    else {
        return false;
    };
    let Some(inner) = quoted.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) else {
        return false;
    };
    let path = inner.replace("'\\''", "'");
    let executable = Path::new(&path);
    executable.is_absolute()
        && executable
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                matches!(
                    name,
                    "devagatchi"
                        | "devagatchi-macos-aarch64"
                        | "devagatchi-macos-x86_64"
                        | "devagatchi-linux-aarch64"
                        | "devagatchi-linux-x86_64"
                )
            })
        && quote(&path) == quoted
}
fn directory(root: &str) -> Result<PathBuf, String> {
    // Resolve Git's effective hook location, including configured hooksPath.
    Ok(PathBuf::from(git::run(
        root,
        &["rev-parse", "--path-format=absolute", "--git-path", "hooks"],
    )?))
}
fn ordinary(path: &Path) -> Result<(), String> {
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("Refusing symlinked hook path: {}", path.display()));
    }
    Ok(())
}
pub fn install(push: bool) -> Result<(), String> {
    let root = git::root(".")?;
    install_at(&root, push)
}
pub fn install_at(root: &str, push: bool) -> Result<(), String> {
    let dir = directory(root)?;
    ordinary(&dir)?;
    // Custom/shared hook managers may serve other repos. Supply manual integration instead.
    if git::run(root, &["config", "--get", "core.hooksPath"]).is_ok() {
        return Err("Custom core.hooksPath detected; no hooks changed. Add `devagatchi hook commit` to your manager's post-commit/post-merge hook and `devagatchi hook rewrite \"$@\"` to post-rewrite. See help hooks.".into());
    }
    let mut changes = vec![];
    for name in NAMES {
        let path = dir.join(name);
        if name == "pre-push" && !push {
            // Repair an existing opt-in hook when the executable moved.
            if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file())
                || !fs::read_to_string(&path).is_ok_and(|s| owned(name, &s))
            {
                continue;
            }
        }
        ordinary(&path)?;
        let expected = script(name)?;
        if let Ok(metadata) = fs::symlink_metadata(&path) {
            if !metadata.is_file() {
                return Err(format!(
                    "Existing {name} hook preserved. See help hooks for manual integration."
                ));
            }
            let contents = fs::read_to_string(&path).map_err(|e| e.to_string())?;
            if contents != expected && !owned(name, &contents) {
                return Err(format!(
                    "Existing {name} hook preserved. See help hooks for manual integration."
                ));
            }
            if contents == expected && executable(&path) {
                continue;
            }
        }
        changes.push((path, expected));
    }
    crate::lifecycle::remember_repo(root)?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for (path, expected) in changes {
        crate::state::atomic_write(&path, expected.as_bytes(), 0o755)?;
    }
    println!(
        "Installed local commit, merge, and rewrite hooks{}.",
        if push { " and pre-push status" } else { "" }
    );
    Ok(())
}
pub fn uninstall() -> Result<(), String> {
    let root = git::root(".")?;
    uninstall_at(&root)
}
pub fn uninstall_at(root: &str) -> Result<(), String> {
    if git::run(root, &["config", "--get", "core.hooksPath"]).is_ok() {
        return Err("Custom core.hooksPath detected; shared hooks were left untouched. Remove the Devagatchi call through your hook manager.".into());
    }
    let dir = directory(root)?;
    ordinary(&dir)?;
    for name in NAMES {
        let path = dir.join(name);
        if fs::symlink_metadata(&path).is_ok() {
            let expected = script(name)?;
            let owned = fs::symlink_metadata(&path).is_ok_and(|m| m.is_file())
                && fs::read_to_string(&path).is_ok_and(|s| s == expected || owned(name, &s));
            if owned {
                fs::remove_file(path).map_err(|e| e.to_string())?;
                println!("Removed {name}");
            } else {
                println!("Kept {name}: not an unchanged Devagatchi hook");
            }
        }
    }
    Ok(())
}
fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o100 != 0)
    }
    #[cfg(not(unix))]
    path.is_file()
}

pub enum SetupState {
    Ready,
    Missing,
    Repair,
    Custom,
}

pub fn setup_state(root: &str) -> Result<SetupState, String> {
    let dir = directory(root)?;
    if git::run(root, &["config", "--get", "core.hooksPath"]).is_ok()
        || fs::symlink_metadata(&dir).is_ok_and(|m| !m.is_dir())
    {
        return Ok(SetupState::Custom);
    }
    let mut missing = false;
    let mut repair = false;
    for name in NAMES {
        let path = dir.join(name);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                missing |= name != "pre-push";
            }
            Err(e) => return Err(e.to_string()),
            Ok(meta) => {
                let contents = if meta.is_file() {
                    fs::read_to_string(&path).ok()
                } else {
                    None
                };
                let expected = script(name)?;
                match contents {
                    Some(contents) if contents == expected || owned(name, &contents) => {
                        repair |= contents != expected || !executable(&path);
                    }
                    _ if name != "pre-push" => return Ok(SetupState::Custom),
                    _ => {}
                }
            }
        }
    }
    Ok(if repair {
        SetupState::Repair
    } else if missing {
        SetupState::Missing
    } else {
        SetupState::Ready
    })
}
pub fn status() -> Result<(), String> {
    let root = git::root(".")?;
    let dir = directory(&root)?;
    println!("Hooks directory: {}", dir.display());
    for name in NAMES {
        let path = dir.join(name);
        let contents = if fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
            fs::read_to_string(&path).unwrap_or_default()
        } else {
            String::new()
        };
        println!(
            "{name}: {}",
            if contents == script(name)? && executable(&path) {
                "installed"
            } else if owned(name, &contents) {
                "repair available (run devagatchi setup)"
            } else if fs::symlink_metadata(&path).is_ok() {
                "existing/custom"
            } else {
                "not installed"
            }
        );
    }
    Ok(())
}

// A short-lived supervisor gives Git its prompt back even during a large catch-up.
// No daemon survives this invocation. On Unix kill the worker's process group,
// including an in-flight Git statistics subprocess, when the time budget expires.
pub fn invoke(args: &[String]) -> Result<(), String> {
    if args.is_empty() || !matches!(args[0].as_str(), "commit" | "rewrite" | "push") {
        return Err("Usage: devagatchi hook commit|rewrite|push".into());
    }
    let mut command = Command::new(env::current_exe().map_err(|e| e.to_string())?);
    command
        .arg("__hook-worker")
        .args(args)
        .env("DEVAGATCHI_HOOK", "1")
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let start = Instant::now();
    loop {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            return Ok(());
        }
        if start.elapsed() > Duration::from_millis(1000) {
            #[cfg(unix)]
            {
                let _ = Command::new("/bin/kill")
                    .arg("-TERM")
                    // A negative PID is the worker group, never a kill option.
                    .arg("--")
                    .arg(format!("-{}", child.id()))
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
            let _ = child.kill();
            let _ = child.wait();
            eprintln!(
                "Devagatchi: work deferred to `devagatchi sync --catch-up` (hook time budget)."
            );
            return Ok(());
        }
        thread::sleep(Duration::from_millis(10));
    }
}
pub fn mappings() -> Result<Vec<(String, String)>, String> {
    let mut input = String::new();
    std::io::stdin()
        .take(1024 * 1024 + 1)
        .read_to_string(&mut input)
        .map_err(|e| e.to_string())?;
    if input.len() > 1024 * 1024 {
        return Err("Rewrite mapping too large; reconcile manually".into());
    }
    input
        .lines()
        .map(|line| {
            let f: Vec<_> = line.split_whitespace().collect();
            if f.len() < 2
                || f[0].is_empty()
                || !git::oid_or_empty(f[0])
                || !git::oid_or_empty(f[1])
            {
                return Err("Invalid rewrite mapping".into());
            }
            Ok((f[0].into(), f[1].into()))
        })
        .collect()
}
