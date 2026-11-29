use std::{
    env,
    io::IsTerminal,
    path::{Path, PathBuf},
    process::ExitCode,
};
mod activity;
mod art;
mod care;
mod distribution;
mod git;
mod help;
mod hooks;
mod lifecycle;
mod progress;
mod state;
use state::{Event, Guard, Pet};
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
#[derive(Clone, Copy, PartialEq)]
enum Scope {
    Auto,
    Global,
    Repo,
    Both,
}
fn parse(args: Vec<String>) -> Result<(Vec<String>, Scope), String> {
    let mut scope = Scope::Auto;
    let mut rest = vec![];
    for arg in args {
        let selected = match arg.as_str() {
            "--global" => Some(Scope::Global),
            "--repo" => Some(Scope::Repo),
            "--both" => Some(Scope::Both),
            _ => None,
        };
        if let Some(s) = selected {
            if scope != Scope::Auto {
                return Err("Use only one of --global, --repo, or --both".into());
            }
            scope = s;
        } else {
            rest.push(arg);
        }
    }
    Ok((rest, scope))
}
fn paths(scope: Scope, mutating: bool) -> Result<Vec<(String, PathBuf)>, String> {
    let root = if scope == Scope::Global {
        None
    } else {
        git::root(".").ok()
    };
    paths_at(scope, mutating, root.as_deref())
}
fn paths_at(
    scope: Scope,
    mutating: bool,
    root: Option<&str>,
) -> Result<Vec<(String, PathBuf)>, String> {
    let global = state::global_path()?;
    let mut items = vec![];
    if scope != Scope::Repo && global.exists() {
        items.push(("Global".into(), global));
    }
    if scope != Scope::Global {
        if let Some(p) = root.map(state::local_path).filter(|p| p.exists()) {
            items.push(("Repository".into(), p));
        }
    }
    if scope == Scope::Both && items.len() != 2 {
        return Err("--both requires a global and repository pet".into());
    }
    if items.is_empty() {
        return Err("No pet in this scope. Run devagatchi init NAME --global or --repo".into());
    }
    if mutating && scope == Scope::Auto && items.len() > 1 {
        return Err("Both pets exist; choose --global, --repo, or --both".into());
    }
    Ok(items)
}
fn paint(text: &str, color: &str) -> String {
    if std::io::stdout().is_terminal()
        && env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
        && env::var("TERM").unwrap_or_default() != "dumb"
    {
        if let Some(c) = state::color(color).filter(|s| !s.is_empty()) {
            return format!("\x1b[{c}m{text}\x1b[0m");
        }
    }
    text.into()
}
const BAR_WIDTH: usize = 20;
fn bar(filled: usize) -> String {
    format!("[{}{}]", "#".repeat(filled), "-".repeat(BAR_WIDTH - filled))
}

fn status(label: &str, pet: &Pet) {
    let v = pet.view(now());
    show_status(label, pet, &v);
}

fn show_status(label: &str, pet: &Pet, v: &state::View) {
    let mood = care::mood(v.food, &v.mode);
    let filled = (v.food * BAR_WIDTH as f64 / 100.).floor() as usize;
    let compact = env::var_os("DEVAGATCHI_HOOK").is_some() && !std::io::stdout().is_terminal();
    if !compact {
        println!("{}", paint(&art::portrait(&pet.species, mood), &pet.color));
    }
    println!(
        "{}",
        paint(
            &format!("Food {} {:.0}/100", bar(filled), v.food),
            &pet.color
        )
    );
    println!(
        "{} the {} · {label} pet\nMood: {} | Care mode: {}",
        pet.name,
        pet.species,
        mood.label(),
        v.mode
    );
}

fn stats(label: &str, pet: &Pet) {
    let totals = &pet.lifetime;
    let level = progress::level_progress(totals.xp);
    println!("{} the {} · {label} pet", pet.name, pet.species);
    println!("Level {}", level.level);
    let xp_bar = if level.level == progress::MAX_LEVEL {
        format!("XP {} Max level", bar(BAR_WIDTH))
    } else {
        let filled = (level.earned * BAR_WIDTH as u64 / level.needed) as usize;
        format!(
            "XP {} {}/{} to level {}",
            bar(filled),
            level.earned,
            level.needed,
            level.level + 1
        )
    };
    println!("{}", paint(&xp_bar, &pet.color));
    println!("Lifetime XP: {}", totals.xp);
    if level.level == progress::MAX_LEVEL {
        println!("Bonus XP: {}", level.earned);
    }
    println!("Commits spotted: {}", totals.commits);
    println!(
        "Git lines changed: {} (+{} / -{})",
        totals.added.saturating_add(totals.deleted),
        totals.added,
        totals.deleted
    );
    println!("Eligible new files: {}", totals.files);
    println!("Manual lines fed: {}", totals.manual_lines);
    println!("Manual feeds recorded: {}", totals.manual_feeds);
    println!("Food earned: {}", pet.view(now()).earned);
    if pet.old_meals > 0 {
        println!("Legacy commit meals: {}", pet.old_meals);
    }
    println!("Connected repositories: {}", pet.repos.len());
}
fn display_pets(pets: Vec<(String, PathBuf)>, detailed: bool) -> Result<(), String> {
    for (label, path) in pets {
        let _guard = Guard::acquire(&path)?;
        let pet = Pet::load(&path)?;
        if detailed {
            stats(&label, &pet);
        } else {
            status(&label, &pet);
        }
    }
    Ok(())
}
fn initialize(args: &[String], scope: Scope) -> Result<(), String> {
    if !(2..=4).contains(&args.len()) || scope == Scope::Both {
        return Err(
            "Usage: devagatchi init NAME [PATH] [cozy|traditional] [--global|--repo]".into(),
        );
    }
    let mode = args.get(3).map(String::as_str).unwrap_or("cozy");
    let pet = adopt(
        &args[1],
        args.get(2).map(String::as_str).unwrap_or("."),
        mode,
        scope,
    )?;
    status(
        if scope == Scope::Repo {
            "Repository"
        } else {
            "Global"
        },
        &pet,
    );
    println!("\n{}", care::GUIDE);
    Ok(())
}

fn adopt(name: &str, checkout: &str, mode: &str, scope: Scope) -> Result<Pet, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().any(char::is_control) || !state::valid_mode(mode) {
        return Err("Use a nonempty name and cozy or traditional mode".into());
    }
    let repo = git::binding(checkout)?;
    let path = if scope == Scope::Repo {
        git::exclude_local(&repo.root)?;
        lifecycle::remember_repo(&repo.root)?;
        state::local_path(&repo.root)
    } else {
        state::global_path()?
    };
    let _guard = Guard::acquire(&path)?;
    if path.exists() {
        return Err("A pet already exists in that scope; it was kept".into());
    }
    let pet = Pet::new(name.into(), mode.into(), repo);
    pet.save(&path)?;
    Ok(pet)
}
fn connect() -> Result<(), String> {
    connect_at(&git::root(".")?)
}
fn connect_at(root: &str) -> Result<(), String> {
    let path = state::global_path()?;
    let _guard = Guard::acquire(&path)?;
    let mut pet = Pet::load(&path)?;
    if pet.repos.iter().any(|r| r.root == root) {
        println!("Repository is already connected.");
        return Ok(());
    }
    pet.repos.push(git::binding(root)?);
    pet.save(&path)?;
    println!("Connected this repository to the global pet. Existing history is the baseline.");
    Ok(())
}
fn sync_selected(scope: Scope, catch_up: bool) -> Result<(), String> {
    let only = if scope == Scope::Global {
        None
    } else {
        git::root(".").ok()
    };
    let only = only.as_deref();
    let mut cache = activity::Cache::default();
    let mut errors = vec![];
    for (label, path) in paths_at(scope, false, only)? {
        let result = (|| -> Result<(), String> {
            let _guard = Guard::acquire(&path)?;
            let mut pet = Pet::load(&path)?;
            let selected = if let Some(root) = only {
                if pet.repos.iter().any(|repo| repo.root == root) {
                    Some(root.to_owned())
                } else {
                    // A global connection covers the shared local branches of linked worktrees.
                    let common = git::common(root)?;
                    let Some(repo) = pet.repos.iter().find(|repo| repo.common == common) else {
                        println!("{label}: this repository is not connected; run devagatchi setup to opt in.");
                        return Ok(());
                    };
                    Some(repo.root.clone())
                }
            } else {
                None
            };
            let before_xp = pet.lifetime.xp;
            let before_events = pet.events.len();
            let report = if catch_up {
                activity::catch_up(&mut pet, selected.as_deref(), &mut cache)
            } else {
                activity::sync(&mut pet, selected.as_deref(), &mut cache)
            };
            if report.commits > 0 || report.checkpoint_changed {
                pet.save(&path)?;
            }
            if report.commits == 0 && !report.errors.is_empty() {
                return Err(report.errors.join("\n"));
            }
            let time = now();
            let after = pet.view(time);
            let earned = if report.commits > 0 {
                after
                    .earned
                    .saturating_sub(pet.view_events(time, before_events).earned)
            } else {
                0
            };
            let xp = pet.lifetime.xp - before_xp;
            println!("{label}: {} new commit(s), +{} / -{} lines, +{earned} food earned, +{xp} XP. Excess food is not banked.",report.commits,report.added,report.deleted);
            if report.pending {
                println!("More history remains; run sync --catch-up again.");
            }
            show_status(&label, &pet, &after);
            if report.errors.is_empty() {
                Ok(())
            } else {
                Err(report.errors.join("\n"))
            }
        })();
        if let Err(e) = result {
            errors.push(format!("{label}: {e}"));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

fn run() -> Result<(), String> {
    let (args, scope) = parse(env::args().skip(1).collect())?;
    if args.len() == 1 && matches!(args[0].as_str(), "--version" | "-V") {
        println!("devagatchi {}", distribution::VERSION);
        return Ok(());
    }
    if args.len() == 1 && matches!(args[0].as_str(), "--help" | "-h") {
        return help::show(None);
    }
    if args.len() == 2 && matches!(args[1].as_str(), "--help" | "-h") {
        return help::show(Some(&args[0]));
    }
    if args.first().is_some_and(|s| s == "help") {
        if args.len() > 2 {
            return Err("Usage: help [command]".into());
        }
        return help::show(args.get(1).map(String::as_str));
    }
    if args.is_empty() {
        return match paths(scope, false) {
            Ok(pets) => display_pets(pets, false),
            Err(_) => help::show(None),
        };
    }
    match args[0].as_str() {
        "setup" => lifecycle::setup(&args[1..], scope),
        "install" if args.len() == 1 && scope == Scope::Auto => lifecycle::install(),
        "update" if args.len() == 1 && scope == Scope::Auto => lifecycle::update(),
        "__after-update" if args.len() == 1 && scope == Scope::Auto => lifecycle::after_update(),
        "uninstall"
            if scope == Scope::Auto
                && (args.len() == 1 || (args.len() == 2 && args[1] == "--purge")) =>
        {
            lifecycle::uninstall(args.len() == 2)
        }
        "init" => initialize(&args, scope),
        "connect" if args.len() == 1 && matches!(scope, Scope::Auto | Scope::Global) => connect(),
        "hooks" if (2..=3).contains(&args.len()) && scope == Scope::Auto => {
            match args[1].as_str() {
                "install" if args.len() == 2 || args[2] == "--push" => {
                    paths(Scope::Auto, false)?;
                    hooks::install(args.len() == 3)?;
                    if state::global_path()?.exists() {
                        connect()?;
                    }
                    Ok(())
                }
                "status" if args.len() == 2 => hooks::status(),
                "uninstall" if args.len() == 2 => hooks::uninstall(),
                _ => Err("Usage: hooks install [--push] | status | uninstall".into()),
            }
        }
        "hook" if args.len() >= 2 && scope == Scope::Auto => hooks::invoke(&args[1..]),
        "__hook-worker" if args.len() >= 2 && scope == Scope::Auto => match args[1].as_str() {
            "commit" => sync_selected(Scope::Auto, false),
            "push" => display_pets(paths(Scope::Auto, false)?, false),
            "rewrite" => {
                let root = git::root(".")?;
                let common = git::common(&root)?;
                let branch = git::run(&root, &["symbolic-ref", "--quiet", "HEAD"])
                    .unwrap_or_else(|_| git::DETACHED_HEAD.into());
                let mappings = hooks::mappings()?;
                let mut errors = vec![];
                for (label, path) in paths_at(Scope::Auto, false, Some(&root))? {
                    let result = (|| -> Result<(), String> {
                        let _guard = Guard::acquire(&path)?;
                        let mut pet = Pet::load(&path)?;
                        activity::rewrite(&mut pet, &root, &common, &branch, &mappings)?;
                        pet.save(&path)?;
                        Ok(())
                    })();
                    if let Err(e) = result {
                        errors.push(format!("{label}: {e}"));
                    }
                }
                if errors.is_empty() {
                    println!("Devagatchi: rewritten commits reconciled without extra meals.");
                    Ok(())
                } else {
                    Err(errors.join("\n"))
                }
            }
            _ => Err("Unknown hook event".into()),
        },
        "sync" if args.len() == 1 || (args.len() == 2 && args[1] == "--catch-up") => {
            sync_selected(scope, args.len() == 2)
        }
        "reconcile" if args.len() == 1 || (args.len() == 2 && args[1] == "--yes") => {
            let root = git::root(".")?;
            let pets = paths_at(scope, false, Some(&root))?;
            if args.len() == 1 {
                if !lifecycle::interactive() {
                    return Err("Reconcile skips pending food and XP. Use sync to count commits. Pass --yes only if you intend to skip the pending commits.".into());
                }
                println!("Reconcile marks the current branch's history as handled. Pending commits on that branch will earn no food or XP. Use sync for normal catch-up.");
                if !lifecycle::confirm("Skip pending commits for the selected pets? [y/N]", false)?
                {
                    println!("Reconcile cancelled.");
                    return Ok(());
                }
            }
            let tips = git::branch_tips(&root)?;
            let Some(current) = &tips.current else {
                return Err("The current checkout has no commits to reconcile.".into());
            };
            let head = &tips.refs[current];
            let common = git::common(&root)?;
            for (label, path) in pets {
                let _guard = Guard::acquire(&path)?;
                let mut pet = Pet::load(&path)?;
                let mut connected = false;
                let mut changed = false;
                for repo in pet.repos.iter_mut().filter(|repo| {
                    repo.common == common && (current != git::DETACHED_HEAD || repo.root == root)
                }) {
                    connected = true;
                    let checkpoint = if let Some(branches) = &mut repo.branches {
                        branches.entry(current.clone()).or_default()
                    } else {
                        &mut repo.head
                    };
                    if checkpoint != head {
                        checkpoint.clone_from(head);
                        changed = true;
                    }
                }
                if changed {
                    pet.save(&path)?;
                    println!("{label}: accepted the current branch history. Pending food and XP on this branch were skipped.");
                } else if connected {
                    println!("{label}: the current branch is already at its saved checkpoint.");
                } else {
                    println!("{label}: this checkout is not connected. Run devagatchi setup to connect it.");
                }
            }
            Ok(())
        }
        "status" | "stats" if args.len() == 1 => {
            display_pets(paths(scope, false)?, args[0] == "stats")
        }
        "feed" | "mode" | "pet" | "color" | "exclude" if args.len() == 2 => {
            let value = &args[1];
            let command = &args[0];
            let count = if command == "feed" {
                let n = value
                    .parse::<u64>()
                    .map_err(|_| "Feed a positive whole number of lines")?;
                if n == 0 {
                    return Err("Feed a positive whole number of lines".into());
                }
                n
            } else {
                0
            };
            if command == "mode" && !state::valid_mode(value)
                || command == "pet" && !state::valid_species(value)
                || command == "color" && state::color(value).is_none()
            {
                return Err("Invalid setting. Run help for that command".into());
            }
            if command == "exclude"
                && (value.is_empty()
                    || Path::new(value).is_absolute()
                    || value.split('/').any(|s| s == "..")
                    || value.chars().any(char::is_control))
            {
                return Err("Use a repository-relative file or directory prefix".into());
            }
            for (label, path) in paths(scope, true)? {
                let _guard = Guard::acquire(&path)?;
                let mut pet = Pet::load(&path)?;
                match command.as_str() {
                    "pet" => pet.species = value.clone(),
                    "color" => pet.color = value.clone(),
                    "exclude" => {
                        if !pet.excludes.contains(value) {
                            pet.excludes.push(value.clone());
                        }
                    }
                    _ => {
                        let at = now();
                        let key = format!("manual:{}:{}", at, pet.events.len());
                        pet.record_event(Event {
                            key,
                            at,
                            added: count,
                            deleted: 0,
                            files: 0,
                            kind: if command == "feed" {
                                "u".into()
                            } else {
                                value.clone()
                            },
                        });
                    }
                }
                pet.save(&path)?;
                status(&label, &pet);
            }
            Ok(())
        }
        _ => Err("Unknown command or arguments. Run devagatchi --help".into()),
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::FAILURE
        }
    }
}
