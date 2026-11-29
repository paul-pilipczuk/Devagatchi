use crate::{
    git, now,
    state::{Event, Pet},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt::Write as _,
};

pub const BATCH: usize = 200;
#[derive(Default)]
pub struct Cache {
    stats: HashMap<String, git::CommitStats>,
    tips: HashMap<String, git::BranchTips>,
}
#[derive(Default)]
pub struct Report {
    pub commits: u64,
    pub added: u64,
    pub deleted: u64,
    pub files: u64,
    pub pending: bool,
    pub checkpoint_changed: bool,
    pub errors: Vec<String>,
}

// Prepare a repository's entire bounded batch before changing pet state. A bad
// repository cannot erase successful work from another global connection.
struct Batch {
    events: Vec<Event>,
    checkpoints: Option<BTreeMap<String, String>>,
    pending: bool,
    errors: Vec<String>,
}

pub fn sync(pet: &mut Pet, only_root: Option<&str>, cache: &mut Cache) -> Report {
    sync_repositories(pet, only_root, cache, false)
}

pub fn catch_up(pet: &mut Pet, only_root: Option<&str>, cache: &mut Cache) -> Report {
    sync_repositories(pet, only_root, cache, true)
}

fn sync_repositories(
    pet: &mut Pet,
    only_root: Option<&str>,
    cache: &mut Cache,
    catch_up: bool,
) -> Report {
    let mut report = Report::default();
    for index in 0..pet.repos.len() {
        if only_root.is_some_and(|r| r != pet.repos[index].root) {
            continue;
        }
        match prepare(pet, index, cache, catch_up) {
            Ok(batch) => {
                for event in batch.events {
                    report.commits += 1;
                    report.added = report.added.saturating_add(event.added);
                    report.deleted = report.deleted.saturating_add(event.deleted);
                    report.files = report.files.saturating_add(event.files);
                    pet.record_event(event);
                }
                if let Some(checkpoints) = batch.checkpoints {
                    report.checkpoint_changed |=
                        pet.repos[index].branches.as_ref() != Some(&checkpoints);
                    pet.repos[index].branches = Some(checkpoints);
                }
                report.errors.extend(
                    batch
                        .errors
                        .into_iter()
                        .map(|error| format!("{}: {error}", pet.repos[index].root)),
                );
                report.pending |= batch.pending;
            }
            Err(error) => report
                .errors
                .push(format!("{}: {error}", pet.repos[index].root)),
        }
    }
    report
}

fn prepare(pet: &Pet, index: usize, cache: &mut Cache, catch_up: bool) -> Result<Batch, String> {
    let repo = &pet.repos[index];
    let tips = match cache.tips.get(&repo.root) {
        Some(tips) => tips,
        None => {
            let tips = git::branch_tips(&repo.root)?;
            cache.tips.entry(repo.root.clone()).or_insert(tips)
        }
    };
    let legacy = repo.branches.is_none();
    let in_hook = std::env::var_os("DEVAGATCHI_HOOK").is_some();
    let mut checkpoints = repo.branches.clone().unwrap_or_default();
    let known: BTreeSet<&str> = checkpoints
        .values()
        .map(String::as_str)
        .chain([repo.baseline.as_str(), repo.head.as_str()])
        .filter(|oid| !oid.is_empty())
        .collect();

    // An old save does not identify the branch of its last checkpoint. During
    // post-commit, allow post-rewrite to record an amend before a divergent
    // legacy checkout is discovered. Manual sync can migrate either history.
    if legacy && !repo.head.is_empty() && in_hook {
        if let Some(head) = tips.current.as_ref().and_then(|name| tips.refs.get(name)) {
            if head != &repo.head
                && tips.parent.as_deref() != Some(repo.head.as_str())
                && !is_ancestor(&repo.root, &repo.head, head)
            {
                return Err("Run devagatchi sync once to start tracking local branches.".into());
            }
        }
    }

    let mut errors = Vec::new();
    let mut included = BTreeSet::new();
    let mut changes = Vec::new();
    for (name, head) in &tips.refs {
        let previous = checkpoints.get(name);
        if previous == Some(head) {
            continue;
        }
        let follows_current_parent = tips.current.as_ref() == Some(name)
            && previous.map(String::as_str) == tips.parent.as_deref()
            && tips.parent.is_some();
        if let Some(previous) = previous {
            if !follows_current_parent && !is_ancestor(&repo.root, previous, head) {
                let display = name.strip_prefix("refs/heads/").unwrap_or(name);
                errors.push(format!("Skipped branch {display}: it no longer follows its saved checkpoint. Use devagatchi reconcile on that branch only if you intend to skip pending food and XP."));
                continue;
            }
        } else if in_hook
            && !legacy
            && tips.current.as_ref() == Some(name)
            && !known.contains(head.as_str())
            && (!known.is_empty() || !pet.seen.is_empty())
        {
            // A first amend on a newly created branch can run post-commit
            // before post-rewrite has a chance to record the new identity.
            let prior_ref = format!("{name}@{{1}}");
            if let Ok(previous) = git::run(
                &repo.root,
                &["rev-parse", "--verify", "--quiet", &prior_ref],
            ) {
                if (known.contains(previous.as_str())
                    || pet.seen.contains(&format!("{}:{previous}", repo.common)))
                    && tips.parent.as_deref() != Some(previous.as_str())
                    && !is_ancestor(&repo.root, &previous, head)
                {
                    continue;
                }
            }
        }
        if !known.contains(head.as_str()) {
            included.insert(head.as_str());
        }
        changes.push((name.clone(), head.clone()));
    }

    let mut ids = Vec::new();
    if !included.is_empty() {
        let current = tips.current.as_ref().and_then(|name| tips.refs.get(name));
        let direct = included.len() == 1
            && current.is_some_and(|id| included.contains(id.as_str()))
            && tips.parent.as_deref().is_some_and(|parent| {
                known.contains(parent) || parent.is_empty() && known.is_empty()
            });
        let listing = if direct && !legacy {
            format!("0 {}\n", current.unwrap())
        } else {
            pending_history(&repo.root, &included, &known, catch_up || legacy)?
        };
        for row in listing.lines() {
            let (timestamp, id) = row.split_once(' ').ok_or("Invalid Git history record")?;
            if legacy
                && timestamp
                    .parse::<u64>()
                    .map_err(|_| "Invalid commit timestamp")?
                    < repo.since
            {
                continue;
            }
            let key = format!("{}:{id}", repo.common);
            if !pet.seen.contains(&key) {
                ids.push((id.to_owned(), key));
                if ids.len() > BATCH {
                    break;
                }
            }
        }
        if !catch_up && (ids.len() > BATCH || !legacy && listing.lines().count() > BATCH) {
            return Err(format!(
                "More than {BATCH} pending commits. Use `devagatchi sync --catch-up`."
            ));
        }
    }
    checkpoints.extend(changes);
    let pending = ids.len() > BATCH;
    let requests: Vec<_> = ids
        .into_iter()
        .take(BATCH)
        .map(|(id, key)| {
            let cache_key = format!("{key}:{:?}", pet.excludes);
            (id, key, cache_key)
        })
        .collect();
    let (missing_ids, missing_keys): (Vec<_>, Vec<_>) = requests
        .iter()
        .filter(|(_, _, cache_key)| !cache.stats.contains_key(cache_key))
        .map(|(id, _, cache_key)| (id.as_str(), cache_key.clone()))
        .unzip();
    cache.stats.extend(missing_keys.into_iter().zip(git::stats(
        &repo.root,
        &missing_ids,
        &pet.excludes,
    )?));
    let time = now();
    let events = requests
        .into_iter()
        .map(|(_, key, cache_key)| {
            let (added, deleted, files, timestamp) = cache.stats[&cache_key];
            Event {
                key,
                at: timestamp.max(repo.since).min(time),
                added,
                deleted,
                files,
                kind: "b".into(),
            }
        })
        .collect();
    Ok(Batch {
        events,
        checkpoints: (!pending).then_some(checkpoints),
        pending,
        errors,
    })
}

fn is_ancestor(root: &str, previous: &str, head: &str) -> bool {
    git::run(root, &["merge-base", "--is-ancestor", previous, head]).is_ok()
}

fn pending_history(
    root: &str,
    included: &BTreeSet<&str>,
    known: &BTreeSet<&str>,
    unbounded_count: bool,
) -> Result<String, String> {
    // Only the ID list is read here, within Git's time and output limits.
    // Diff statistics are still computed for at most BATCH unseen commits.
    let limit = format!("--max-count={}", BATCH + 1);
    let mut args = vec![
        "rev-list",
        "--topo-order",
        "--reverse",
        "--timestamp",
        "--ignore-missing",
        "--stdin",
    ];
    if !unbounded_count {
        args.push(&limit);
    }
    let mut input = String::new();
    for tip in included {
        writeln!(input, "{tip}").unwrap();
    }
    for tip in known {
        writeln!(input, "^{tip}").unwrap();
    }
    git::revisions(root, &args, input)
}

pub fn rewrite(
    pet: &mut Pet,
    root: &str,
    common: &str,
    branch: &str,
    mappings: &[(String, String)],
) -> Result<(), String> {
    for repo in &mut pet.repos {
        if repo.common != common {
            continue;
        }
        for (old, new) in mappings {
            let old_key = format!("{}:{old}", repo.common);
            let new_key = format!("{}:{new}", repo.common);
            let tracked = repo
                .branches
                .as_ref()
                .is_some_and(|branches| branches.values().any(|tip| tip == old));
            if branch != git::DETACHED_HEAD || repo.root == root {
                if let Some(tip) = repo
                    .branches
                    .as_mut()
                    .and_then(|branches| branches.get_mut(branch))
                {
                    if tip == old {
                        tip.clone_from(new);
                    }
                }
            }
            if tracked || pet.seen.contains(&old_key) || *old == repo.head || *old == repo.baseline
            {
                pet.seen.insert(new_key);
            }
            if *old == repo.baseline {
                repo.baseline = new.clone();
            }
            if *old == repo.head {
                repo.head = new.clone();
            }
        }
    }
    Ok(())
}
