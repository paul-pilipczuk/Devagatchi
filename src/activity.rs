use crate::{
    git, now,
    state::{Event, Pet},
};
use std::collections::HashMap;

pub const BATCH: usize = 200;
#[derive(Default)]
pub struct Cache {
    stats: HashMap<String, git::CommitStats>,
    tips: HashMap<String, (String, Option<String>)>,
}
#[derive(Default)]
pub struct Report {
    pub commits: u64,
    pub added: u64,
    pub deleted: u64,
    pub files: u64,
    pub pending: bool,
    pub errors: Vec<String>,
}

// Prepare a repository's entire bounded batch before changing pet state. A bad
// repository cannot erase successful work from another global connection.
struct Batch {
    events: Vec<Event>,
    head: String,
    pending: bool,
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
                pet.repos[index].head = batch.head;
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
    let (head, direct_parent) = match cache.tips.get(&repo.root) {
        Some(tip) => tip.clone(),
        None => {
            let tip = git::tip(&repo.root)?;
            cache.tips.insert(repo.root.clone(), tip.clone());
            tip
        }
    };
    if head.is_empty() || head == repo.head {
        return Ok(Batch {
            events: vec![],
            head: repo.head.clone(),
            pending: false,
        });
    }
    let listing = if direct_parent.as_deref() == Some(repo.head.as_str()) {
        // An ordinary commit directly on the checkpoint is the entire range.
        head.clone()
    } else {
        pending_history(&repo.root, &repo.head, &head, catch_up)?
    };
    if !catch_up && listing.lines().count() > BATCH {
        return Err(format!("More than {BATCH} pending commits. Use `devagatchi sync --catch-up`, or reconcile to baseline without feeding."));
    }
    let ids: Vec<_> = listing
        .lines()
        .map(|id| (id, format!("{}:{id}", repo.common)))
        .filter(|(_, key)| !pet.seen.contains(key))
        .take(BATCH + 1)
        .collect();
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
        .map(|(id, _, cache_key)| (*id, cache_key.clone()))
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
        head: if pending { repo.head.clone() } else { head },
        pending,
    })
}

fn pending_history(
    root: &str,
    previous: &str,
    head: &str,
    catch_up: bool,
) -> Result<String, String> {
    if !previous.is_empty() {
        git::run(root, &["merge-base", "--is-ancestor", previous, head])
            .map_err(|_| "The current branch does not follow the saved Git checkpoint. A branch switch or rewrite can cause this. Sync skipped this checkout. Use `devagatchi reconcile` only if you want to accept the current history and skip its pending food and XP.".to_string())?;
    }
    let exclusion = format!("^{previous}");
    let limit = format!("--max-count={}", BATCH + 1);
    let mut args = vec!["rev-list", "--topo-order", "--reverse"];
    if !catch_up {
        args.push(&limit);
    }
    args.push(head);
    if !previous.is_empty() {
        args.push(&exclusion);
    }
    // Explicit catch-up reads the ID list within Git's output cap. Statistics
    // are still computed for at most BATCH unseen commits per repository.
    git::run(root, &args)
}

pub fn rewrite(pet: &mut Pet, root: &str, mappings: &[(String, String)]) -> Result<(), String> {
    for repo in &mut pet.repos {
        if repo.root != root {
            continue;
        }
        for (old, new) in mappings {
            let old_key = format!("{}:{old}", repo.common);
            let new_key = format!("{}:{new}", repo.common);
            if pet.seen.contains(&old_key) || *old == repo.head || *old == repo.baseline {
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
