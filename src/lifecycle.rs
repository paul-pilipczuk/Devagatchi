use crate::{
    distribution::{self, Uninstaller},
    git, hooks,
    state::{self, Guard, Pet},
    Scope,
};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    process::Command,
};

fn registry() -> Result<PathBuf, String> {
    Ok(state::global_path()?.with_file_name("known-repos.txt"))
}

fn read_repos(path: &Path) -> Result<BTreeSet<String>, String> {
    state::reject_symlink(path)?;
    match fs::read_to_string(path) {
        Ok(rows) => rows.lines().map(state::decode).collect(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeSet::new()),
        Err(e) => Err(e.to_string()),
    }
}

pub fn remember_repo(root: &str) -> Result<(), String> {
    let path = registry()?;
    let _guard = Guard::acquire(&path)?;
    let mut repos = read_repos(&path)?;
    if repos.insert(root.to_owned()) {
        let rows = repos
            .iter()
            .map(|root| state::encode(root) + "\n")
            .collect::<String>();
        state::atomic_write(&path, rows.as_bytes(), 0o600)?;
    }
    Ok(())
}

pub fn interactive() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

fn read_prompt(label: &str) -> Result<String, String> {
    print!("{label} ");
    io::stdout().flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    let n = io::stdin()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    if n == 0 {
        return Err("Prompt cancelled".into());
    }
    Ok(line.trim().into())
}

pub fn confirm(label: &str, default: bool) -> Result<bool, String> {
    loop {
        match read_prompt(label)?.to_ascii_lowercase().as_str() {
            "" => return Ok(default),
            "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => println!("Enter y or n."),
        }
    }
}

fn configure_hooks(
    root: &str,
    requested: Option<bool>,
    quiet_if_ready: bool,
) -> Result<(), String> {
    if requested == Some(false) {
        println!("Hook setup skipped. Use devagatchi sync to process activity manually.");
        return Ok(());
    }
    let prompt = match hooks::setup_state(root)? {
        hooks::SetupState::Ready => {
            remember_repo(root)?;
            if !quiet_if_ready {
                println!("Automatic feeding is enabled in this checkout.");
            }
            return Ok(());
        }
        hooks::SetupState::Custom => {
            println!("Existing hooks stay in place. Use devagatchi sync or see devagatchi help hooks for integration.");
            return Ok(());
        }
        hooks::SetupState::Missing => "Enable automatic feeding in this checkout? [Y/n]",
        hooks::SetupState::Repair => "Repair Devagatchi hooks in this checkout? [Y/n]",
    };
    let enable = match requested {
        Some(enable) => enable,
        None if interactive() => confirm(prompt, true)?,
        None => false,
    };
    if enable {
        hooks::install_at(root, false)?;
    } else if !quiet_if_ready {
        println!(
            "Run devagatchi setup --hooks to enable automatic feeding, or use devagatchi sync."
        );
    }
    Ok(())
}

pub fn setup(args: &[String], scope: Scope) -> Result<(), String> {
    let usage = "Usage: devagatchi setup [NAME] [--global|--repo] [--hooks|--no-hooks]";
    if scope == Scope::Both {
        return Err(usage.into());
    }
    let mut name = None;
    let mut enable_hooks = None;
    for arg in args {
        match arg.as_str() {
            "--hooks" if enable_hooks.is_none() => enable_hooks = Some(true),
            "--no-hooks" if enable_hooks.is_none() => enable_hooks = Some(false),
            value if !value.starts_with('-') && name.is_none() => name = Some(value.to_owned()),
            _ => return Err(usage.into()),
        }
    }
    let root = git::root(".")
        .map_err(|_| "Run devagatchi setup inside the Git checkout you want to use.")?;
    let global = state::global_path()?;
    let local = state::local_path(&root);
    let scope = match scope {
        Scope::Auto if !global.exists() && local.exists() => Scope::Repo,
        Scope::Auto => Scope::Global,
        selected => selected,
    };
    let path = if scope == Scope::Repo {
        &local
    } else {
        &global
    };
    if path.exists() {
        let pet = Pet::load(path)?;
        println!("Using existing pet {}.", pet.name);
        if scope == Scope::Global {
            crate::connect_at(&root)?;
        }
    } else {
        let name = match name {
            Some(name) => name,
            None if interactive() => {
                let name = read_prompt("Pet name [Mochi]")?;
                if name.is_empty() {
                    "Mochi".into()
                } else {
                    name
                }
            }
            None => {
                return Err(format!(
                    "{usage}\nSupply a name to adopt a pet without a terminal."
                ))
            }
        };
        let pet = crate::adopt(&name, &root, "cozy", scope)?;
        println!("Adopted {}.", pet.name);
    }
    remember_repo(&root)?;
    configure_hooks(&root, enable_hooks, false)
}

pub fn install() -> Result<(), String> {
    let bin = distribution::install()?;
    let dir = bin.parent().unwrap();
    println!(
        "Put {} on PATH and use {} if another copy comes first.",
        dir.display(),
        bin.display()
    );
    if interactive()
        && git::root(".").is_ok()
        && confirm(
            "Set up this checkout and enable automatic feeding? [Y/n]",
            true,
        )?
    {
        let status = Command::new(&bin)
            .arg("setup")
            .arg("--hooks")
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err(format!(
                "Installed at {}. Run devagatchi setup again to finish repository setup.",
                bin.display()
            ));
        }
    } else {
        println!("Next step: run devagatchi setup --hooks in each Git checkout you want to use.");
    }
    Ok(())
}

pub fn update() -> Result<(), String> {
    if let Some(bin) = distribution::update()?.filter(|_| interactive()) {
        // On Linux the running process may refer to a deleted executable after rename.
        let status = Command::new(bin)
            .arg("__after-update")
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            println!("Run devagatchi setup to finish hook setup for this checkout.");
        }
    }
    Ok(())
}

pub fn after_update() -> Result<(), String> {
    if !interactive() {
        return Ok(());
    }
    let Ok(root) = git::root(".") else {
        return Ok(());
    };
    let global = state::global_path()?;
    let connected = state::local_path(&root).exists()
        || global.exists()
            && Pet::load(&global)?
                .repos
                .iter()
                .any(|repo| repo.root == root);
    if connected {
        configure_hooks(&root, None, true)?;
    } else if global.exists() {
        println!("Run devagatchi setup to connect this checkout.");
    }
    Ok(())
}

fn save_files(base: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    for suffix in ["", ".v1.bak", ".tmp"] {
        let mut path = base.as_os_str().to_owned();
        path.push(suffix);
        let path = PathBuf::from(path);
        let info = match fs::symlink_metadata(&path) {
            Ok(info) => info,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        if !info.is_file() {
            return Err(format!(
                "Refusing to delete non-file pet data: {}",
                path.display()
            ));
        }
        // Protect an unrelated checkout file with the same name.
        let mut header = [0; 13];
        fs::File::open(&path)
            .and_then(|mut file| file.read_exact(&mut header))
            .map_err(|e| format!("Could not inspect {}: {e}", path.display()))?;
        if !matches!(
            &header,
            b"devagatchi-v1" | b"devagatchi-v2" | b"devagatchi-v3" | b"devagatchi-v4"
        ) {
            return Err(format!("Unrecognized pet save: {}", path.display()));
        }
        paths.push(path);
    }
    Ok(paths)
}

pub fn uninstall(purge: bool) -> Result<(), String> {
    let uninstall = Uninstaller::detect()?;
    let global = state::global_path()?;
    let mut repos = read_repos(&registry()?)?;
    if let Ok(root) = git::root(".") {
        repos.insert(root);
    }
    if global.exists() {
        match Pet::load(&global) {
            Ok(pet) => repos.extend(pet.repos.into_iter().map(|repo| repo.root)),
            Err(e) => eprintln!("Could not discover older connections from the global save: {e}"),
        }
    }
    let mut accessible = Vec::new();
    for root in &repos {
        if Path::new(root).is_absolute() && git::root(root).is_ok_and(|path| path == *root) {
            accessible.push(root);
        } else {
            eprintln!("Skipping unavailable checkout {root}.");
        }
    }
    let remove_pets = if purge {
        true
    } else if interactive() {
        !confirm("Keep saved pets? [Y/n]", true)?
    } else {
        false
    };

    let mut locked_saves = Vec::new();
    let mut remove_paths = Vec::new();
    if remove_pets {
        for base in
            std::iter::once(global).chain(accessible.iter().map(|root| state::local_path(root)))
        {
            if !save_files(&base)?.is_empty() {
                let guard = Guard::acquire(&base)?;
                remove_paths.extend(save_files(&base)?);
                locked_saves.push(guard);
            }
        }
        if !remove_paths.is_empty() {
            println!("Saved pet files to remove:");
            for path in &remove_paths {
                println!("  {}", path.display());
            }
            if interactive() && !confirm("Delete these saved pets? [y/N]", false)? {
                println!("Uninstall cancelled.");
                return Ok(());
            }
        }
    }

    for root in accessible {
        if let Err(error) = hooks::uninstall_at(root) {
            eprintln!("Hooks in {root} were left for manual cleanup: {error}");
        }
    }
    uninstall.remove()?;
    for path in remove_paths {
        fs::remove_file(&path).map_err(|e| format!("Could not remove {}: {e}", path.display()))?;
    }
    if !remove_pets {
        println!("Saved pets were kept for reinstall.");
    }
    println!("Devagatchi uninstalled.");
    Ok(())
}
