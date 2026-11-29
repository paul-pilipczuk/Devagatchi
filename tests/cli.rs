use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Sandbox(PathBuf);
impl Sandbox {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "devagatchi-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("repo")).unwrap();
        Self(root)
    }
    fn command(&self, args: &[&str]) -> Command {
        self.command_at(std::path::Path::new(env!("CARGO_BIN_EXE_devagatchi")), args)
    }
    fn command_at(&self, executable: &std::path::Path, args: &[&str]) -> Command {
        let mut c = Command::new(executable);
        c.args(args)
            .current_dir(self.0.join("repo"))
            .env("XDG_DATA_HOME", self.0.join("data"))
            .env("DEVAGATCHI_BIN_DIR", self.0.join("managed bin"))
            .env("NO_COLOR", "1");
        c
    }
    fn cli(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }
    fn ok(&self, args: &[&str]) -> String {
        let o = self.cli(args);
        assert!(
            o.status.success(),
            "{:?}: {}",
            args,
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8(o.stdout).unwrap()
    }
    fn git(&self, args: &[&str]) -> String {
        self.git_at(&self.0.join("repo"), args)
    }
    fn git_at(&self, root: &std::path::Path, args: &[&str]) -> String {
        let o = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .env("XDG_DATA_HOME", self.0.join("data"))
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "Git: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into()
    }
    fn setup(&self) {
        self.git(&["init", "-q"]);
        self.git(&["config", "commit.gpgsign", "false"]);
    }
    fn commit(&self, name: &str, contents: &str) {
        fs::write(self.0.join("repo").join(name), contents).unwrap();
        self.git(&["add", name]);
        self.git(&["commit", "-qm", "work"]);
    }
    fn global(&self) -> PathBuf {
        self.0.join("data/devagatchi/pet.txt")
    }
    fn managed(&self) -> PathBuf {
        self.0.join("managed bin/devagatchi")
    }
    fn installed(&self, args: &[&str]) -> Command {
        self.command_at(&self.managed(), args)
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn scopes_keep_pets_independent_and_ignore_local_data() {
    let s = Sandbox::new();
    s.setup();
    s.ok(&["init", "Mochi"]);
    s.ok(&["init", "Scout", "--repo"]);
    let status = s.ok(&["status"]);
    for text in ["Mochi", "Scout", "Food [", "Mood:", "Care mode: cozy"] {
        assert!(status.contains(text));
    }
    assert!(!status.contains("Lifetime XP:"));
    assert!(!status.contains("Commits spotted:"));
    assert!(!s.cli(&["feed", "25"]).status.success());
    s.ok(&["feed", "25", "--both"]);
    assert!(s.ok(&["stats", "--global"]).contains("Food earned: 15"));
    assert!(s.ok(&["stats", "--repo"]).contains("Food earned: 15"));
    assert_eq!(
        s.ok(&["stats", "--both"]).matches("Lifetime XP: 0").count(),
        2
    );
    assert!(s
        .git(&["check-ignore", ".devagatchi.local"])
        .contains(".devagatchi.local"));
    let before = fs::read(s.global()).unwrap();
    assert!(!s.cli(&["init", "Replace"]).status.success());
    assert_eq!(before, fs::read(s.global()).unwrap());
    assert!(!s.cli(&["init", "X", "--repo", "--global"]).status.success());
}
#[test]
fn line_stats_fan_out_and_sync_is_idempotent() {
    let s = Sandbox::new();
    s.setup();
    s.ok(&["init", "Mochi"]);
    s.ok(&["init", "Scout", "--repo"]);
    s.commit("file.txt", &"hello\n".repeat(25));
    assert_eq!(s.ok(&["stats"]).matches("Lifetime XP: 0").count(), 2);
    let out = s.ok(&["sync"]);
    assert_eq!(out.matches("+25 / -0 lines, +23 food").count(), 2);
    assert_eq!(out.matches("+16 XP").count(), 2);
    let state = fs::read(s.global()).unwrap();
    assert!(s.ok(&["sync"]).contains("0 new commit(s)"));
    assert_eq!(state, fs::read(s.global()).unwrap());
    s.commit("file.txt", &"hello\n".repeat(100));
    let out = s.ok(&["sync"]);
    assert_eq!(out.matches("+75 / -0 lines, +20 food").count(), 2);
    s.commit("Cargo.lock", &"generated\n".repeat(100));
    assert!(s.ok(&["sync"]).contains("+0 / -0 lines, +5 food"));
    s.git(&["mv", "file.txt", "renamed.txt"]);
    s.git(&["commit", "-qm", "rename"]);
    assert!(s.ok(&["sync"]).contains("+0 / -0 lines, +5 food"));
    s.commit("renamed.txt", &"hello\n".repeat(90));
    assert!(s.ok(&["sync"]).contains("+0 / -10 lines"));
    let stats = s.ok(&["stats"]);
    for line in [
        "Level 2",
        "XP [########------------] 15/34 to level 3",
        "Lifetime XP: 45",
        "Commits spotted: 5",
        "Git lines changed: 110 (+100 / -10)",
        "Eligible new files: 1",
    ] {
        assert_eq!(
            stats.lines().filter(|row| *row == line).count(),
            2,
            "{line}"
        );
    }
}
#[test]
fn legacy_migration_preserves_identity_and_totals() {
    let s = Sandbox::new();
    s.setup();
    s.commit("first", "a\n");
    let head = s.git(&["rev-parse", "HEAD"]);
    let root = s.0.join("repo").to_string_lossy().to_string();
    let hex: String = root.bytes().map(|b| format!("{b:02x}")).collect();
    fs::create_dir_all(s.global().parent().unwrap()).unwrap();
    fs::write(
        s.global(),
        format!(
            "devagatchi-v1\n4d6f636869\ncozy\n{hex}\n{}\n8\n42\n1\ndog\n3\ngreen\n",
            head.trim()
        ),
    )
    .unwrap();
    let out = s.ok(&["status"]);
    assert!(out.contains("Mochi the dog"));
    let out = s.ok(&["stats"]);
    assert!(out.contains("Lifetime XP: 0"));
    assert!(out.contains("Commits spotted: 8"));
    assert!(out.contains("Manual lines fed: 42"));
    s.ok(&["color", "cyan"]);
    assert!(fs::read_to_string(s.global())
        .unwrap()
        .starts_with("devagatchi-v4"));
    assert!(s.ok(&["sync"]).contains("0 new commit(s)"));
    assert!(s.global().with_extension("txt.v1.bak").exists());
}

#[test]
fn v2_stats_credit_recorded_commits_once_and_preserve_care() {
    let s = Sandbox::new();
    s.setup();
    s.ok(&["init", "M"]);
    s.ok(&["feed", "400"]);
    s.commit("work", &"x\n".repeat(25));
    s.ok(&["sync"]);
    let expected_stats = s.ok(&["stats"]);

    // Version 2 has the same event rows, but has no lifetime record.
    let saved = fs::read_to_string(s.global()).unwrap();
    let v2 = saved
        .replacen("devagatchi-v4", "devagatchi-v2", 1)
        .lines()
        .filter(|row| *row != "B" && !row.starts_with("B\t") && !row.starts_with("T\t"))
        .map(|row| format!("{row}\n"))
        .collect::<String>();
    fs::write(s.global(), &v2).unwrap();
    let stats = s.ok(&["stats"]);
    for line in [
        "Lifetime XP: 16",
        "Commits spotted: 1",
        "Manual lines fed: 400",
        "Manual feeds recorded: 1",
    ] {
        assert!(stats.lines().any(|row| row == line), "{line}");
    }
    assert_eq!(stats, expected_stats);
    assert_eq!(fs::read_to_string(s.global()).unwrap(), v2);
    s.ok(&["mode", "traditional"]);
    assert_eq!(s.ok(&["stats"]), stats);
    s.commit("work", &"x\n".repeat(26));
    let before = fs::read(s.global()).unwrap();
    let denied = s.cli(&["reconcile"]);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("skips pending food and XP"));
    assert_eq!(before, fs::read(s.global()).unwrap());
    s.ok(&["reconcile", "--yes"]);
    assert!(s.ok(&["sync"]).contains("0 new commit(s)"));
    assert_eq!(s.ok(&["stats"]), stats);
    assert_eq!(
        fs::read_to_string(s.global())
            .unwrap()
            .lines()
            .filter(|row| row.starts_with("T\t"))
            .count(),
        1
    );
}

#[test]
fn level_100_stats_show_bonus_xp_from_later_commits() {
    let s = Sandbox::new();
    s.setup();
    s.ok(&["init", "M"]);
    // Start one XP short of the cap to exercise crossing it in a real sync.
    let path = s.global();
    let save = fs::read_to_string(&path).unwrap();
    fs::write(
        path,
        save.replace(
            "T\t0\t0\t0\t0\t0\t0\t0\n",
            "T\t0\t0\t0\t0\t0\t0\t14118116\n",
        ),
    )
    .unwrap();
    assert!(s.ok(&["stats"]).contains("Level 99"));
    s.commit("work", "one\n");
    s.ok(&["sync"]);
    s.ok(&["feed", "625"]);
    s.commit("work", "one\ntwo\n");
    s.ok(&["sync"]);
    let stats = s.ok(&["stats"]);
    for line in [
        "Level 100",
        "XP [####################] Max level",
        "Lifetime XP: 14118140",
        "Bonus XP: 23",
    ] {
        assert!(stats.lines().any(|row| row == line), "{line}");
    }
}
#[test]
fn manual_and_git_lines_share_budget_and_invalid_inputs_do_not_write() {
    let s = Sandbox::new();
    s.setup();
    s.ok(&["init", "M"]);
    s.ok(&["feed", "25"]);
    s.commit("x", &"x\n".repeat(75));
    assert!(s.ok(&["sync"]).contains("+23 food"));
    let before = fs::read(s.global()).unwrap();
    for args in [
        vec!["feed", "0"],
        vec!["feed", "-1"],
        vec!["color", "invalid"],
        vec!["mode", "invalid"],
        vec!["exclude", "../outside"],
    ] {
        assert!(!s.cli(&args).status.success());
    }
    assert_eq!(before, fs::read(s.global()).unwrap());
}
#[test]
fn global_multiple_repositories_and_custom_excludes() {
    let s = Sandbox::new();
    s.setup();
    s.ok(&["init", "M"]);
    s.ok(&["exclude", "generated"]);
    fs::create_dir_all(s.0.join("repo/generated")).unwrap();
    s.commit("generated/output", "x\n");
    assert!(s.ok(&["sync"]).contains("+5 food"));
    let other = s.0.join("other");
    fs::create_dir(&other).unwrap();
    assert!(Command::new("git")
        .args(["init", "-q"])
        .arg(&other)
        .status()
        .unwrap()
        .success());
    let out = s
        .command(&["connect"])
        .current_dir(&other)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(s
        .ok(&["stats", "--global"])
        .contains("Connected repositories: 2"));
}
#[test]
fn help_before_setup_and_all_settings() {
    let s = Sandbox::new();
    assert!(s.ok(&[]).contains("USAGE"));
    for c in [
        "init", "status", "stats", "feed", "mode", "pet", "color", "connect", "exclude", "help",
    ] {
        assert!(s.ok(&[c, "--help"]).contains("USAGE"));
    }
    s.setup();
    s.ok(&["init", "M"]);
    for c in [
        "cyan", "green", "yellow", "blue", "magenta", "red", "white", "off",
    ] {
        assert!(!s.ok(&["color", c]).contains('\x1b'));
    }
    for pet in ["cat", "dog", "bird", "lizard"] {
        assert!(s.ok(&["pet", pet]).contains(&format!("M the {pet}")));
    }
}

#[test]
fn hooks_feed_both_preserve_amends_and_uninstall_cleanly() {
    let s = Sandbox::new();
    s.setup();
    s.ok(&["init", "M"]);
    s.ok(&["init", "R", "--repo"]);
    s.ok(&["hooks", "install", "--push"]);
    assert!(s
        .ok(&["hooks", "status"])
        .contains("post-commit: installed"));
    s.commit("food.txt", &"x\n".repeat(25));
    assert!(s.ok(&["stats", "--global"]).contains("Food earned: 23"));
    assert!(s.ok(&["stats", "--repo"]).contains("Food earned: 23"));
    s.git(&["branch", "same-tip"]);
    assert!(s.ok(&["sync"]).contains("0 new commit(s)"));
    s.git(&["commit", "--amend", "-qm", "rewritten work"]);
    assert!(s.ok(&["sync"]).contains("0 new commit(s)"));
    assert!(s.ok(&["stats", "--global"]).contains("Commits spotted: 1"));
    assert_eq!(s.ok(&["stats"]).matches("Lifetime XP: 16").count(), 2);
    // Revisit the rewrite from before the first commit to exercise the saved alias.
    let state = fs::read_to_string(s.global()).unwrap();
    assert_eq!(
        state.lines().filter(|row| row.starts_with("S\t")).count(),
        1
    );
    let rewind = state
        .lines()
        .filter(|row| !row.starts_with("B\t"))
        .map(|row| format!("{row}\n"))
        .collect::<String>();
    assert_ne!(rewind, state);
    fs::write(s.global(), rewind).unwrap();
    assert!(s.ok(&["sync", "--global"]).contains("0 new commit(s)"));
    s.git(&["switch", "-qc", "fresh-branch"]);
    s.git(&["commit", "--amend", "-qm", "First action on new branch"]);
    assert!(s.ok(&["sync"]).contains("0 new commit(s)"));
    assert_eq!(s.ok(&["stats"]).matches("Lifetime XP: 16").count(), 2);
    let before = fs::read(s.global()).unwrap();
    s.ok(&["hook", "push"]);
    assert_eq!(before, fs::read(s.global()).unwrap());
    s.ok(&["hooks", "uninstall"]);
    assert!(s
        .ok(&["hooks", "status"])
        .contains("post-commit: not installed"));
}

#[cfg(unix)]
#[test]
fn hook_batches_only_git_metadata_and_statistics() {
    use std::os::unix::fs::PermissionsExt;

    let s = Sandbox::new();
    s.setup();
    s.ok(&["init", "M"]);
    s.ok(&["init", "R", "--repo"]);
    s.commit("original", "one\ntwo\n");
    let main = s.git(&["branch", "--show-current"]);
    s.git(&["switch", "-qc", "side"]);
    let renamed = "odd\tname\nwith newline";
    s.git(&["mv", "original", renamed]);
    let repo = s.0.join("repo");
    fs::write(repo.join("blank"), "").unwrap();
    fs::write(repo.join("binary"), b"\0binary").unwrap();
    s.git(&["add", "blank", "binary"]);
    s.git(&["commit", "-qm", "Rename and add files"]);
    s.git(&["commit", "--allow-empty", "-qm", "Empty"]);
    s.git(&["switch", main.trim()]);
    s.commit("on-main", "main\n");
    s.git(&["merge", "--no-ff", "-qm", "Merge", "side"]);
    for name in [renamed, "blank", "binary", "on-main"] {
        fs::remove_file(repo.join(name)).unwrap();
    }

    let bin = s.0.join("bin");
    fs::create_dir(&bin).unwrap();
    let shim = bin.join("git");
    fs::write(
        &shim,
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$DEVAGATCHI_GIT_TRACE\"\nPATH=\"$DEVAGATCHI_REAL_PATH\" exec git \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
    let trace = s.0.join("git-trace");
    let real_path = std::env::var("PATH").unwrap();
    let out = s
        .command(&["hook", "commit"])
        .env("PATH", format!("{}:{real_path}", bin.display()))
        .env("DEVAGATCHI_REAL_PATH", real_path)
        .env("DEVAGATCHI_GIT_TRACE", &trace)
        .output()
        .unwrap();
    assert!(out.status.success());
    let output = String::from_utf8(out.stdout).unwrap();
    assert_eq!(output.matches("5 new commit(s), +3 / -0 lines").count(), 2);
    assert_eq!(output.matches("+38 XP").count(), 2);
    let trace = fs::read_to_string(trace).unwrap();
    let calls: Vec<_> = trace
        .lines()
        .filter(|line| line.contains(" log "))
        .collect();
    assert_eq!(calls.len(), 1, "{trace}");
    for flag in [
        "--raw",
        "--numstat",
        "--no-ext-diff",
        "--no-textconv",
        "--no-notes",
    ] {
        assert!(calls[0].split_whitespace().any(|arg| arg == flag));
    }
    assert!(!calls[0]
        .split_whitespace()
        .any(|arg| matches!(arg, "-p" | "--patch")));
    for line in trace.lines() {
        assert!(
            [" rev-parse ", " rev-list ", " for-each-ref ", " log "]
                .iter()
                .any(|verb| line.contains(verb)),
            "Unexpected Git call: {line}"
        );
    }
    assert_eq!(s.ok(&["stats"]).matches("Eligible new files: 3").count(), 2);
}
#[test]
fn existing_hooks_and_shared_managers_are_untouched() {
    let s = Sandbox::new();
    s.setup();
    s.ok(&["init", "M"]);
    let path = s.0.join("repo/.git/hooks/post-commit");
    fs::write(&path, "#!/bin/sh\necho existing\n").unwrap();
    assert!(!s.cli(&["hooks", "install"]).status.success());
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "#!/bin/sh\necho existing\n"
    );
    s.ok(&["hooks", "uninstall"]);
    assert!(path.exists());
    s.git(&["config", "core.hooksPath", "custom-hooks"]);
    assert!(!s.cli(&["hooks", "install"]).status.success());
    assert!(!s.0.join("repo/custom-hooks").exists());
}
#[test]
fn catch_up_is_bounded_and_does_not_skip_branches() {
    let s = Sandbox::new();
    s.setup();
    s.ok(&["init", "M"]);
    // Empty commits still exercise the full traversal and duplicate ledger.
    for _ in 0..201 {
        s.git(&["commit", "--allow-empty", "-qm", "work"]);
    }
    assert!(!s.cli(&["sync"]).status.success());
    assert!(s
        .ok(&["sync", "--catch-up"])
        .contains("More history remains"));
    assert!(s.ok(&["sync", "--catch-up"]).contains("1 new commit(s)"));
    assert!(s.ok(&["stats"]).contains("Commits spotted: 201"));
    assert!(s.ok(&["sync"]).contains("0 new commit(s)"));
}
#[test]
fn worktrees_share_global_duplicate_protection_but_keep_local_pets() {
    let s = Sandbox::new();
    s.setup();
    s.commit("baseline", "b\n");
    s.ok(&["init", "G"]);
    let other = s.0.join("worktree");
    s.git(&["worktree", "add", "-b", "other", other.to_str().unwrap()]);
    assert!(s
        .command(&["init", "R", "--repo"])
        .current_dir(&other)
        .output()
        .unwrap()
        .status
        .success());
    s.commit("food", "x\n");
    s.ok(&["sync"]);
    assert!(s.ok(&["stats", "--global"]).contains("Commits spotted: 1"));
    let head = s.git(&["rev-parse", "HEAD"]);
    let out = Command::new("git")
        .arg("-C")
        .arg(&other)
        .args(["merge", "--ff-only", head.trim()])
        .output()
        .unwrap();
    assert!(out.status.success());
    let out = s.command(&["sync"]).current_dir(&other).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = Command::new("git")
        .arg("-C")
        .arg(&other)
        .args(["commit", "--allow-empty", "-qm", "Agent commit"])
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap();
    assert!(out.status.success());
    let out = s.command(&["sync"]).current_dir(&other).output().unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("Global: 1 new commit(s)"));
    assert!(s.ok(&["stats", "--global"]).contains("Commits spotted: 2"));
}
#[test]
fn first_amend_in_linked_worktree_does_not_reward_existing_work_twice() {
    let s = Sandbox::new();
    s.setup();
    s.commit("baseline", "b\n");
    s.ok(&["init", "G"]);
    s.ok(&["hooks", "install"]);
    s.commit("food", "x\n");
    assert!(s.ok(&["stats"]).contains("Lifetime XP: 13"));
    let worktree = s.0.join("agent");
    s.git(&["worktree", "add", "-b", "agent", worktree.to_str().unwrap()]);
    s.git_at(
        &worktree,
        &["commit", "--amend", "-qm", "Agent amended existing work"],
    );
    assert!(s.ok(&["sync"]).contains("0 new commit(s)"));
    assert!(s.ok(&["stats"]).contains("Lifetime XP: 13"));
}

#[test]
fn concurrent_feeding_preserves_state_and_locks_release_after_exit() {
    let s = Sandbox::new();
    s.setup();
    s.ok(&["init", "M"]);
    let mut children = vec![];
    for _ in 0..8 {
        children.push(
            s.command(&["feed", "1"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        );
    }
    let successes = children
        .iter_mut()
        .map(|c| c.wait().unwrap().success())
        .filter(|success| *success)
        .count();
    let stats = s.ok(&["stats"]);
    assert!(stats.contains(&format!("Manual lines fed: {successes}")));
    assert!(stats.contains(&format!("Manual feeds recorded: {successes}")));
    s.ok(&["feed", "1"]);
}

#[cfg(unix)]
#[test]
fn hook_timeout_terminates_worker_and_git_subprocesses() {
    use std::os::unix::fs::PermissionsExt;
    let s = Sandbox::new();
    s.setup();
    s.ok(&["init", "M"]);
    let bin = s.0.join("bin");
    fs::create_dir(&bin).unwrap();
    let shim = bin.join("git");
    fs::write(&shim, "#!/bin/sh\nsleep 10\n").unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
    let start = std::time::Instant::now();
    let out = s
        .command(&["hook", "commit"])
        .env(
            "PATH",
            format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
        )
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("hook time budget"));
    assert!(start.elapsed() < std::time::Duration::from_secs(3));
    // Lock acquisition still works after timeout.
    s.ok(&["feed", "1"]);
}

#[test]
fn unavailable_repo_does_not_discard_successful_global_sync() {
    let s = Sandbox::new();
    s.setup();
    s.ok(&["init", "M"]);
    let other = s.0.join("other");
    fs::create_dir(&other).unwrap();
    assert!(Command::new("git")
        .args(["init", "-q"])
        .arg(&other)
        .status()
        .unwrap()
        .success());
    assert!(s
        .command(&["connect"])
        .current_dir(&other)
        .output()
        .unwrap()
        .status
        .success());
    fs::rename(&other, s.0.join("unavailable")).unwrap();
    s.commit("work", "hello\n");
    let out = s.cli(&["sync", "--global"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("1 new commit(s)"));
    assert!(s.ok(&["stats", "--global"]).contains("Commits spotted: 1"));
    let before = fs::read(s.global()).unwrap();
    s.cli(&["sync", "--global"]);
    assert_eq!(before, fs::read(s.global()).unwrap());
}
#[test]
fn recorded_events_protect_against_missing_seen_rows_and_duplicates_are_rejected() {
    let s = Sandbox::new();
    s.setup();
    s.ok(&["init", "M"]);
    s.commit("work", "hello\n");
    s.ok(&["sync"]);
    let state = fs::read_to_string(s.global()).unwrap();
    let mut rows: Vec<String> = state
        .lines()
        .filter(|r| !r.starts_with("S\t"))
        .map(str::to_string)
        .collect();
    let r = rows.iter_mut().find(|r| r.starts_with("R\t")).unwrap();
    let mut fields: Vec<_> = r.split('\t').map(str::to_string).collect();
    fields[4] = String::new();
    *r = fields.join("\t");
    fs::write(s.global(), rows.join("\n") + "\n").unwrap();
    assert!(s.ok(&["sync"]).contains("0 new commit(s)"));
    let mut saved = fs::read_to_string(s.global()).unwrap();
    let event = saved
        .lines()
        .find(|r| r.starts_with("E\t"))
        .unwrap()
        .to_string();
    saved += &format!("{event}\n");
    fs::write(s.global(), &saved).unwrap();
    assert!(!s.cli(&["feed", "1"]).status.success());
    assert_eq!(saved, fs::read_to_string(s.global()).unwrap());
}
#[test]
fn custom_hook_directory_is_preserved_even_for_owned_scripts() {
    let s = Sandbox::new();
    s.setup();
    s.ok(&["init", "M"]);
    s.ok(&["hooks", "install"]);
    // A shared hook manager can point at scripts that look exactly like ours.
    s.git(&["config", "core.hooksPath", ".git/hooks"]);
    let path = s.0.join("repo/.git/hooks/post-commit");
    let before = fs::read(&path).unwrap();
    assert!(!s.cli(&["hooks", "uninstall"]).status.success());
    assert_eq!(before, fs::read(path).unwrap());
}

#[test]
fn setup_reuses_pets_and_repairs_owned_hooks_after_install() {
    let s = Sandbox::new();
    s.setup();
    assert!(s
        .ok(&["setup", "Mochi", "--no-hooks"])
        .contains("Adopted Mochi"));
    let hook = s.0.join("repo/.git/hooks/post-commit");
    assert!(!hook.exists());
    let before = fs::read(s.global()).unwrap();
    assert!(s
        .ok(&["setup", "Replacement"])
        .contains("Using existing pet Mochi"));
    assert_eq!(before, fs::read(s.global()).unwrap());
    assert!(!hook.exists());
    s.ok(&["hooks", "install", "--push"]);
    let first = fs::read_to_string(&hook).unwrap();
    s.ok(&["install"]);
    assert!(s.managed().is_file());
    let out = s.installed(&["setup", "--hooks"]).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let replaced = fs::read_to_string(&hook).unwrap();
    assert_ne!(first, replaced);
    let exe = s.managed().canonicalize().unwrap();
    assert!(replaced.contains(exe.to_str().unwrap()));
    assert!(fs::read_to_string(s.0.join("repo/.git/hooks/pre-push"))
        .unwrap()
        .contains(exe.to_str().unwrap()));
    assert_eq!(before, fs::read(s.global()).unwrap());
    let custom = s.0.join("repo/.git/hooks/post-merge");
    fs::write(&custom, "#!/bin/sh\necho other\n").unwrap();
    let out = s.installed(&["setup", "--hooks"]).output().unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("Existing hooks stay in place"));
    assert_eq!(
        fs::read_to_string(custom).unwrap(),
        "#!/bin/sh\necho other\n"
    );
}

#[test]
fn uninstall_keeps_pets_and_custom_hooks_then_reinstall_reuses_saves() {
    let s = Sandbox::new();
    s.setup();
    s.ok(&["install"]);
    for args in [
        ["setup", "Mochi", "--global", "--hooks"],
        ["setup", "Scout", "--repo", "--hooks"],
    ] {
        assert!(s.installed(&args).status().unwrap().success());
    }
    let local = s.0.join("repo/.devagatchi.local");
    let global_before = fs::read(s.global()).unwrap();
    let local_before = fs::read(&local).unwrap();
    let hooks = s.0.join("repo/.git/hooks");
    let edited = hooks.join("post-merge");
    let mut contents = fs::read_to_string(&edited).unwrap();
    contents.push_str("# Local customization\n");
    fs::write(&edited, &contents).unwrap();

    let out = s
        .installed(&["uninstall"])
        .current_dir(&s.0)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("Saved pets were kept"));
    assert!(!s.managed().exists());
    assert!(!hooks.join("post-commit").exists());
    assert!(!hooks.join("post-rewrite").exists());
    assert_eq!(contents, fs::read_to_string(edited).unwrap());
    assert_eq!(global_before, fs::read(s.global()).unwrap());
    assert_eq!(local_before, fs::read(local).unwrap());

    s.ok(&["install"]);
    let out = s.installed(&["stats", "--both"]).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Mochi") && text.contains("Scout"));
}

#[test]
fn uninstall_purge_finds_repo_only_pets_without_hooks() {
    let s = Sandbox::new();
    s.setup();
    s.ok(&["install"]);
    assert!(s
        .installed(&["setup", "Scout", "--repo", "--no-hooks"])
        .status()
        .unwrap()
        .success());
    let local = s.0.join("repo/.devagatchi.local");
    let out = s
        .installed(&["uninstall", "--purge"])
        .current_dir(&s.0)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains(".devagatchi.local"));
    assert!(!local.exists());
    assert!(!s.managed().exists());
}

#[cfg(unix)]
#[test]
fn uninstall_prompt_defaults_to_keep_and_can_cancel_purge() {
    let s = Sandbox::new();
    s.setup();
    s.ok(&["install"]);
    let data = s.0.join("data");
    assert!(s
        .installed(&["setup", "Mochi", "--hooks"])
        .status()
        .unwrap()
        .success());
    let prior = fs::read(s.global()).unwrap();
    let script = r#"
import errno, os, pty, select, subprocess, sys, time

def run(responses):
    master, slave = pty.openpty()
    process = subprocess.Popen([sys.argv[1], "uninstall"], stdin=slave, stdout=slave, stderr=slave)
    os.close(slave)
    try:
        output = b""
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and select.select([master], [], [], max(0, deadline - time.monotonic()))[0]:
            try:
                chunk = os.read(master, 4096)
            except OSError as exc:
                if exc.errno != errno.EIO:
                    raise
                break
            if not chunk:
                break
            output += chunk
            while responses and responses[0][0] in output:
                _, answer = responses.pop(0)
                os.write(master, answer)
        assert not responses, output
        assert process.wait(timeout=2) == 0, output
        return output
    finally:
        if process.poll() is None:
            process.kill()
            process.wait()
        os.close(master)

assert b"Uninstall cancelled." in run([(b"Keep saved pets? [Y/n]", b"n\n"), (b"Delete these saved pets? [y/N]", b"\n")])
assert os.path.isfile(sys.argv[1])
assert b"Saved pets were kept" in run([(b"Keep saved pets? [Y/n]", b"\n")])
assert not os.path.exists(sys.argv[1])
"#;
    let out = Command::new("python3")
        .args(["-c", script])
        .arg(s.managed())
        .current_dir(s.0.join("repo"))
        .env("XDG_DATA_HOME", data)
        .env("DEVAGATCHI_BIN_DIR", s.0.join("managed bin"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(prior, fs::read(s.global()).unwrap());
}

#[cfg(unix)]
#[test]
fn update_validates_a_version_pinned_release_before_replacing_binary() {
    use std::os::unix::fs::PermissionsExt;

    let s = Sandbox::new();
    s.setup();
    s.ok(&["install"]);
    s.ok(&["setup", "Mochi", "--no-hooks"]);
    let pet_before = fs::read(s.global()).unwrap();
    let binary_before = fs::read(s.managed()).unwrap();
    let fixtures = s.0.join("fixtures");
    fs::create_dir(&fixtures).unwrap();
    let asset = format!(
        "devagatchi-{}-{}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let payload = fixtures.join(&asset);
    fs::write(&payload, "#!/bin/sh\nprintf 'devagatchi 99.0.0\\n'\n").unwrap();
    let version = fixtures.join("version.txt");
    fs::write(&version, format!("v{}\n", env!("CARGO_PKG_VERSION"))).unwrap();
    let hash = fixtures.join(format!("{asset}.sha256"));
    fs::write(&hash, "0".repeat(64)).unwrap();
    let shim = fixtures.join("curl");
    fs::write(
        &shim,
        r#"#!/bin/sh
set -eu
while [ "$1" != --output ]; do shift; done
output=$2
url=$3
printf '%s\n' "$url" >> "$DEVAGATCHI_DOWNLOADS"
case "$url" in
  */releases/latest/download/version.txt|*/releases/download/v99.0.0/*)
    cp "$DEVAGATCHI_RELEASE_FIXTURES/${url##*/}" "$output" ;;
  *) exit 1 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
    let downloads = s.0.join("urls");
    let run = || {
        s.installed(&["update"])
            .env(
                "PATH",
                format!("{}:{}", fixtures.display(), std::env::var("PATH").unwrap()),
            )
            .env("DEVAGATCHI_RELEASE_FIXTURES", &fixtures)
            .env("DEVAGATCHI_DOWNLOADS", &downloads)
            .output()
            .unwrap()
    };
    assert!(run().status.success());
    assert_eq!(fs::read_to_string(&downloads).unwrap().lines().count(), 1);
    fs::write(version, "v99.0.0\n").unwrap();
    let failure = run();
    assert!(!failure.status.success());
    assert!(String::from_utf8_lossy(&failure.stderr).contains("checksum did not match"));
    assert_eq!(binary_before, fs::read(s.managed()).unwrap());
    let checksum = if std::env::consts::OS == "macos" {
        Command::new("shasum")
            .args(["-a", "256"])
            .arg(&payload)
            .output()
            .unwrap()
    } else {
        Command::new("sha256sum").arg(&payload).output().unwrap()
    };
    assert!(checksum.status.success());
    fs::write(hash, checksum.stdout).unwrap();
    let out = run();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(fs::read(payload).unwrap(), fs::read(s.managed()).unwrap());
    assert_eq!(pet_before, fs::read(s.global()).unwrap());
}

#[test]
fn sync_without_hooks_credits_other_branches_and_guards_rewrites() {
    let s = Sandbox::new();
    s.setup();
    s.commit("base", "baseline\n");
    let baseline = s.git(&["rev-parse", "HEAD"]);
    s.ok(&["init", "Mochi"]);
    fs::write(s.0.join("repo/agent.txt"), "work\n").unwrap();
    assert!(s.ok(&["sync"]).contains("0 new commit(s)"));
    s.git(&["add", "agent.txt"]);
    s.git(&["commit", "-qm", "Agent work"]);
    assert!(s.ok(&["sync"]).contains("1 new commit(s), +1 / -0 lines"));
    assert!(s.ok(&["stats"]).contains("Lifetime XP: 13"));

    let original = s.git(&["branch", "--show-current"]);
    s.git(&["switch", "-qc", "other-work", baseline.trim()]);
    s.commit("other.txt", "more work\n");
    s.git(&["switch", original.trim()]);
    assert!(s.ok(&["sync"]).contains("1 new commit(s), +1 / -0 lines"));
    assert!(s.ok(&["stats"]).contains("Lifetime XP: 26"));
    s.git(&["merge", "--no-ff", "-qm", "Merge agent work", "other-work"]);
    assert!(s.ok(&["sync"]).contains("1 new commit(s), +0 / -0 lines"));
    assert!(s.ok(&["stats"]).contains("Lifetime XP: 26"));

    let before = fs::read(s.global()).unwrap();
    s.git(&["branch", "-f", "other-work", baseline.trim()]);
    let out = s.cli(&["sync"]);
    assert!(!out.status.success());
    assert!(!String::from_utf8_lossy(&out.stdout).contains("0 new commit(s)"));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Skipped branch other-work"));
    assert_eq!(before, fs::read(s.global()).unwrap());
    s.commit("more.txt", "still working\n");
    let out = s.cli(&["sync"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("1 new commit(s), +1 / -0 lines"));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Skipped branch other-work"));
    assert!(s.ok(&["stats"]).contains("Lifetime XP: 39"));
}

#[test]
fn legacy_branch_checkpoints_recover_recent_commits_without_baseline_rewards() {
    let s = Sandbox::new();
    s.setup();
    s.commit("base", "baseline\n");
    let original = s.git(&["branch", "--show-current"]);
    let baseline = s.git(&["rev-parse", "HEAD"]);
    s.ok(&["init", "Mochi"]);
    let raw = fs::read_to_string(s.global()).unwrap();
    let legacy = raw
        .lines()
        .filter(|row| *row != "B" && !row.starts_with("B\t"))
        .map(|row| format!("{row}\n"))
        .collect::<String>()
        .replacen("devagatchi-v4", "devagatchi-v3", 1);
    fs::write(s.global(), legacy).unwrap();
    s.git(&["switch", "-qc", "archived"]);
    let old = Command::new("git")
        .arg("-C")
        .arg(s.0.join("repo"))
        .args(["commit", "--allow-empty", "-qm", "Old work"])
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .env("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
        .output()
        .unwrap();
    assert!(old.status.success());
    s.git(&["switch", "-qc", "agent", baseline.trim()]);
    s.commit("agent.txt", "pending work\n");
    s.git(&["switch", original.trim()]);

    assert!(s.ok(&["sync"]).contains("1 new commit(s), +1 / -0 lines"));
    assert!(s.ok(&["stats"]).contains("Lifetime XP: 13"));
    let before = fs::read_to_string(s.global()).unwrap();
    assert!(before.starts_with("devagatchi-v4"));
    assert!(s.ok(&["sync"]).contains("0 new commit(s)"));
    assert_eq!(fs::read_to_string(s.global()).unwrap(), before);
}
