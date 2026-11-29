# Devagatchi 🐾

An offline terminal companion for developers. Feed it with Git activity, give it a name and a color, and choose cozy or traditional care. No AI at runtime, accounts, telemetry, network features, or third-party Rust dependencies.

## Install and set up

Devagatchi runs on macOS and Linux. Download the binary for your platform and its matching `.sha256` file from the [GitHub Releases page](https://github.com/paul-pilipczuk/Devagatchi/releases/latest). For example, on Apple Silicon:

```sh
shasum -a 256 -c devagatchi-macos-aarch64.sha256
chmod +x devagatchi-macos-aarch64
./devagatchi-macos-aarch64 install
```

Use `sha256sum -c` on Linux. Run the downloaded installer after the checksum check succeeds. The installer copies the executable to `~/.local/bin` or an absolute directory set in `DEVAGATCHI_BIN_DIR`. Keep that directory on your `PATH`. In a Git checkout, the installer offers to set up that repo.

Run this in any repo you want to use:

```sh
devagatchi setup
```

Setup reuses your saved pet or asks for a name. It offers to enable automatic feeding in that repo or repair an older Devagatchi hook. Choose `--repo` to set up a pet specific to this checkout. In scripts, use `devagatchi setup Mochi --global --hooks` to opt in without a prompt, or pass `--no-hooks` to skip hook setup. Repositories with custom hooks can use `devagatchi sync` or the integration shown by `devagatchi help hooks`.

## Update or uninstall

```sh
devagatchi update
devagatchi uninstall
```

`update` checks for a stable GitHub Release and verifies the download before replacing the managed executable. It keeps saved pets and offers hook setup or repair only when needed in the current connected repo. Hooks and pet commands work offline. Use `devagatchi sync` after updating to catch up on committed work. `reconcile` is only for intentionally skipping pending rewards after a branch rewrite.

`uninstall` removes the installed executable and recognized Devagatchi hooks from known checkouts. It keeps pet saves by default, including when run in a script. Choose to delete pets at the prompt or use `devagatchi uninstall --purge` for a script. Reinstalling reuses retained saves. Custom hooks and hook managers stay in place. Run `devagatchi hooks uninstall` in an older repo-only checkout if it predates the checkout registry and was outside the current repo during uninstall.

To build from source instead, use Rust 1.89+ and Git:

```sh
git clone https://github.com/paul-pilipczuk/Devagatchi.git
cd Devagatchi
cargo install --path . --offline --force
```

After upgrading an older Cargo install to a build with these commands, run `devagatchi install` once to opt in to managed updates. Use the installed path it prints or put that directory first on `PATH`. Run `devagatchi setup` in an existing checkout if its hook still points to the old executable. For a Cargo-managed copy, `devagatchi uninstall` delegates binary removal to Cargo.

## Global and repository pets

| Scope | Storage | Activity |
| --- | --- | --- |
| Global | `$XDG_DATA_HOME/devagatchi/pet.txt`, or `~/.local/share/devagatchi/pet.txt` | Local branches of connected repositories |
| Repository | `.devagatchi.local` at the checkout root | Local branches of that repository |

`devagatchi connect` connects the current repository to the global pet without installing hooks. Hook installation connects it too. Nothing scans your computer for repositories.

Connecting a new repo sets the history of all existing local branches as the baseline. On the first sync of an older save, Devagatchi preserves the previous checkpoint and considers additional branch commits dated since enrollment.

If both pets exist, the same commit can feed **both**, without splitting the reward. Each pet has its own daily allowance, fullness, and care mode. Your global pet may earn a smaller incremental reward if it has already received activity from other repositories that day.

Repository state, its backup, temporary file, and lock are added to Git's local exclude file during initialization. They are not intended to be committed. A linked worktree can have its own repository pet; connected worktrees share the global pet's commit identity so the same commit is not rewarded twice. Separate clones are separate repository identities.

## Food rules

Food ranges from **0 to 100**. Additions and deletions have equal value. Each pet's daily food allowance is calculated from cumulative eligible activity:

```text
L = added + deleted lines, including manual feeds, for one UTC day
C = newly tracked commits; F = eligible new text files, for that UTC day
Line reward = min(60, floor(3 × sqrt(L)))
Commit reward = min(25, 5 × C)
File reward = min(15, 3 × F)
Daily food earned = min(100, line reward + commit reward + file reward)
New reward = updated daily allowance − already earned daily allowance
```

| Daily activity | Food earned |
| --- | ---: |
| 5 lines, 3 commits, no new files | 21 |
| 25 lines, 1 commit, 1 new file | 23 |
| 100 lines, 2 commits, no new files | 40 |
| 650 lines, 2 commits, 3 new files | 79 |
| 650 lines, 5 commits, 5 new files | 100 |

Splitting lines across commits does not increase the line reward. Each newly tracked commit adds up to 5 food and each eligible added text file adds up to 3, including an empty text file, subject to their component caps. All rewards share the daily cap. Food above 100 is discarded, not banked. Food earned still consumes the daily allowance when the pet is full. This is a game, not a code-quality or productivity metric.

- Text code, tests, and documentation count.
- Binary files, whitespace-only edits, and pure detected renames add no line or new-file reward. Empty commits still earn the commit bonus.
- Merge commits earn the commit bonus but no line or new-file reward; previously unseen ordinary ancestor commits can count. Merge-resolution-only changes do not earn line or file rewards.
- Known generated/dependency directories (`node_modules`, `vendor`, `target`, `dist`, `build`), common lockfiles, source maps, and minified JS/CSS are excluded. These heuristics cannot identify every generated file.
- Use `devagatchi exclude generated --global` to exclude another repository-relative file or directory prefix from future meals. Exclusions are per pet and apply to its connected repositories; they are literal prefixes, not globs. They do not undo past rewards.
- Human and agent commits are treated equally. Activity is repository-wide, not filtered by author. Imported work after connection can count too.
- Manual `feed 25` adds 25 eligible lines to today's allowance; it does **not** directly add 25 food or refill the bar.

Previously recorded events retain their original rules. On a transition day, previous lines and food count toward the new line and daily caps; new commit and file bonuses use the new rules. The ledger records commit IDs, counts, timestamps, and small settings. Paths are used transiently to filter statistics; source contents and patches are not stored. Commit time determines the reward day and decay, clamped between repository enrollment and the current time. Consequently catching up old activity does not give a fresh full meal today. Commit timestamps are not a tamper-proof measure of work.

## Food bar and care

A full bar lasts **72 hours in cozy** or **24 hours in traditional** with no further meals. Decay is continuous and calculated when a command runs, including time while the app is closed.

| Food | Cozy | Traditional |
| --- | --- | --- |
| 80–100 | Happy | Happy |
| 40–less than 80 | Content | Content |
| Above 0–less than 40 | Sleepy | Hungry |
| 0 | Sleepy / resting | Very hungry |

Cozy pets never become hungry. Neither mode causes death or lost progress. Feeding adds food rather than resetting a timer. Switching mode applies the old decay rate up to the change, then the new rate going forward. It does not refill food.

The current mood controls the animal's expression. `devagatchi status` shows the portrait, food bar, mood, and care mode. Colors appear in interactive terminals. Redirected output, `TERM=dumb`, and a nonempty `NO_COLOR` disable them. Hooks show compact output to noninteractive clients such as agents.

## XP and lifetime stats

`devagatchi stats` shows each applicable pet's level, XP progress to the next level, and lifetime totals. Git additions, deletions, and eligible new files are counted separately from manual feeding. Both global and repository pets can earn the full XP for the same commit.

Each newly tracked commit with at least one eligible changed line or new file earns **10 base XP**, plus **a logarithmic line bonus** of `floor(log2(1 + changed lines))` (up to 12 XP) and **2 XP per eligible new file** (up to 6 XP). A one-line edit earns 11 XP, a 25-line new file earns 16 XP, and a single commit can earn up to 28 XP. Commits with no eligible changes still count in lifetime commits. Manual feeds, empty commits, and merges with no eligible statistics award zero XP.

XP is independent of food and care mode. It keeps accumulating when the food bar is full or the daily food cap has been reached. Repeated syncs and recognized rewrites preserve the existing commit's award.

Pets start at level 1. Level 2 takes 30 XP, and each following level costs 11.5% more than the previous one, with the increase rounded up. The bar shows XP earned within the current level. At level 100 the bar stays full and further XP counts toward both lifetime XP and uncapped bonus XP.

| Level | Total XP required |
| ---: | ---: |
| 2 | 30 |
| 10 | 454 |
| 25 | 3,621 |
| 50 | 60,592 |
| 75 | 928,190 |
| 100 | 14,118,117 |

## Commands

| Command | Behavior |
| --- | --- |
| `devagatchi setup` | Reuse or adopt a pet and set up the current checkout |
| `devagatchi` / `devagatchi status` | Show applicable global and repository pets |
| `devagatchi stats` | Show XP progress and lifetime activity for applicable pets |
| `devagatchi install` | Install this executable for the current user |
| `devagatchi update` | Install the latest stable release |
| `devagatchi uninstall [--purge]` | Remove the CLI and owned hooks. Saves are kept by default. |
| `devagatchi init Mochi --global` | Adopt a global pet and connect this repo |
| `devagatchi init Scout --repo` | Adopt a pet in this checkout |
| `devagatchi connect` | Connect this checkout to the global pet |
| `devagatchi sync` | Process all local branches in this repo for both applicable pets. Outside a repo, process global connections. |
| `devagatchi sync --global` | Process all repositories connected to the global pet |
| `devagatchi sync --repo` | Process only the current repository pet |
| `devagatchi sync --catch-up` | Process up to 200 pending commits per repo; repeat if more remain |
| `devagatchi feed 25 --both` | Feed 25 manual lines to each pet's daily allowance |
| `devagatchi mode cozy --global` | Set cozy or traditional decay |
| `devagatchi pet dog --repo` | Choose cat, dog, bird, or lizard |
| `devagatchi color green --global` | Choose cyan, green, yellow, blue, magenta, red, white, or off |
| `devagatchi exclude generated --global` | Add a prefix exclusion for future work |
| `devagatchi reconcile [--yes]` | Recovery only. Advance the checkpoint and skip pending food and XP. |
| `devagatchi hooks install` | Install commit, merge, and rewrite hooks |
| `devagatchi hooks install --push` | Also display status **before** pushes; no extra push reward |
| `devagatchi hooks status` | Inspect the effective hooks directory |
| `devagatchi hooks uninstall` | Remove only unchanged hooks owned by Devagatchi |
| `devagatchi --help` / `devagatchi help sync` | Full help / command-specific help |

Use `--global`, `--repo`, or `--both` for status, stats, and settings. If both pets exist, manual feeding and settings changes require an explicit scope. `--both` requires both pets. Automatic Git feeding updates each pet independently: if one is busy, a later sync can retry it without feeding the other twice. A global sync saves progress from healthy repositories even if another connected repository is unavailable; the command reports the failed repositories and exits with an error so you can retry them.

## Hooks, history, and resource use

Hooks are opt-in per repository. Installation refuses to overwrite existing hooks or replace a configured `core.hooksPath`; automatic uninstall also leaves custom/shared hook directories untouched; use your existing hook manager's integration instead:

```sh
# In post-commit and post-merge:
devagatchi hook commit || :
# In post-rewrite, preserving Git's stdin and arguments:
devagatchi hook rewrite "$@" || :
# Optional pre-push status only:
devagatchi hook push || :
```

Keep your existing hooks' behavior and exit status when integrating these calls. Git has no standard local post-push hook, so the optional push display runs before the push and does not claim success.

Recorded amendment/rebase mappings mark rewritten commits as already handled, without an extra reward. Additional edits made while amending an already rewarded commit are conservatively not rewarded. Sync reads all local branches, including branches checked out in linked worktrees. Tags and remote-tracking refs are outside its scope. A commit shared by several branches earns rewards once per pet. An unrecognized rewrite skips the affected branch while other branches can still earn rewards. Run `reconcile` on the rewritten branch only if you want to skip its pending rewards. Arbitrary history rewrites and cherry-picks with new IDs are not a general plagiarism or duplicate-patch detector.

- Hooks and pet commands run offline. Installation updates contact GitHub only when you run `devagatchi update`.
- One short-lived hook supervisor/worker. Hook work has a 1-second budget; failures never reject Git operations. On Unix a timed-out worker and its Git subprocess group are terminated. A later `sync --catch-up` retries unfinished work.
- Normal sync refuses ranges above 200 commits. Explicit catch-up processes 200 unprocessed commits per repository per call. Individual Git subprocesses have a 5-second limit and output is capped at 16 MiB. Large files/history can be deferred or rejected rather than consuming unbounded resources.
- Devagatchi asks Git for statistics on unprocessed commits in batches and reuses the results between pets with matching exclusions. A commit directly on the saved checkpoint skips the history range scan.
- OS file locks and atomic replacement protect concurrent updates. A crash releases the lock automatically; the small `.lock` file can remain and is not evidence of a stuck process.
- Lifetime activity and XP use one totals record per pet. The activity ledger keeps one copy of each recorded commit ID and retains separate IDs for recognized rewrites. The ledger supports food replay and commit deduplication.

## Upgrading to 0.4.2

Existing 0.4 pets get XP for eligible commit activity already recorded in their saves. Older records that lack new-file counts receive credit for their recorded lines. The app reads those records locally without rescanning Git. `status` and `stats` leave the save untouched. The first command that writes the save also stores the lifetime totals in the new format. Older binaries require an older save format.

## Upgrading from 0.3

Existing global pets are recognized automatically. Name, appearance, color, tracked repository, and lifetime totals are retained. Initial food is derived from the old last-fed timestamp using the chosen mode's full-bar duration; the previous timed moods are replaced by food-level moods.

The first state-changing operation writes the new format and keeps a `.v1.bak` copy of the original save. The 0.3 save knew how many commits were spotted and lines were fed manually. Those totals carry forward. XP starts with eligible commit activity recorded from 0.4 onward.

## Privacy

**Version 0.4 changes the privacy boundary:** Git reads committed file contents locally to calculate line statistics. Devagatchi's hooks and sync request numeric counts, paths, and change metadata from Git. Devagatchi filters the paths and stores counts and commit metadata. Source files, patches, and commit messages stay out of the app. External diff helpers, text conversion, and lazy fetching are disabled.

State includes local repository paths and is not encrypted. Keep it private if those paths are sensitive. Devagatchi sends no analytics and has no AI runtime. The update command contacts GitHub to retrieve release files. Git push itself can use the network independently of the pet.

## Contributing and license

Run `cargo fmt --check`, `cargo test --offline`, `cargo clippy --offline --all-targets -- -D warnings`, and `python3 scripts/check_secrets.py`. The secret scan checks common patterns in publishable files and reachable history; it is not a guarantee that every secret is detected.

Submit only code/artwork you have the right to contribute under the [MIT license](LICENSE). Devagatchi is independent and is not affiliated with or endorsed by Bandai, Bandai Namco, or OpenAI. The license does not grant rights to third-party trademarks.
