use crate::state::{self, Guard};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

const RELEASES: &str = "https://github.com/paul-pilipczuk/Devagatchi/releases";
const INSTALL_MARKER: &[u8] = b"devagatchi-managed-v1\n";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

struct Managed {
    bin: PathBuf,
    marker: PathBuf,
}

impl Managed {
    fn paths() -> Result<Self, String> {
        let dir = env::var_os("DEVAGATCHI_BIN_DIR")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|s| PathBuf::from(s).join(".local/bin")))
            .ok_or("Set HOME or DEVAGATCHI_BIN_DIR")?;
        if !dir.is_absolute() {
            return Err("Installation directory must be an absolute path".into());
        }
        Ok(Self {
            bin: dir.join("devagatchi"),
            marker: dir.join(".devagatchi-install"),
        })
    }

    fn owned(&self) -> Result<bool, String> {
        state::reject_symlink(&self.marker)?;
        state::reject_symlink(&self.bin)?;
        match fs::read(&self.marker) {
            Ok(contents) if contents == INSTALL_MARKER => Ok(true),
            Ok(_) => Err(format!(
                "Unknown installation marker {}",
                self.marker.display()
            )),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.to_string()),
        }
    }

    fn is_running(&self, exe: &Path) -> bool {
        self.bin.canonicalize().is_ok_and(|path| path == exe)
    }

    fn lock(&self) -> Result<Guard, String> {
        Guard::acquire(&self.marker)
    }
}

// Staging beside the live binary lets rename replace it atomically on Unix.
struct Staging(PathBuf);

impl Staging {
    fn new(parent: &Path) -> Result<Self, String> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = parent.join(format!(".devagatchi-stage-{}-{nonce}", std::process::id()));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path).map_err(|e| e.to_string())?;
        Ok(Self(path))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn executable() -> Result<PathBuf, String> {
    env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|e| e.to_string())
}

fn make_executable(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    fs::File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(|e| e.to_string())
}

pub fn install() -> Result<PathBuf, String> {
    let managed = Managed::paths()?;
    let _guard = managed.lock()?;
    let owned = managed.owned()?;
    if managed.bin.exists() {
        if owned {
            println!(
                "Devagatchi is already installed at {}.",
                managed.bin.display()
            );
            return Ok(managed.bin);
        }
        return Err(format!("An existing executable is at {}. Choose a different DEVAGATCHI_BIN_DIR or move the existing executable first.", managed.bin.display()));
    }
    let stage = Staging::new(managed.bin.parent().unwrap())?;
    let candidate = stage.0.join("devagatchi");
    fs::copy(executable()?, &candidate).map_err(|e| e.to_string())?;
    make_executable(&candidate)?;
    // Reserve the destination without replacing a file that appeared during setup.
    if !owned {
        state::atomic_write(&managed.marker, INSTALL_MARKER, 0o600)?;
    }
    if let Err(e) = fs::hard_link(&candidate, &managed.bin) {
        if !owned {
            let _ = fs::remove_file(&managed.marker);
        }
        return Err(format!("Could not install {}: {e}", managed.bin.display()));
    }
    println!("Installed Devagatchi at {}.", managed.bin.display());
    Ok(managed.bin)
}

fn stable_version(input: &str) -> Result<[u64; 3], String> {
    let parts: Vec<_> = input.split('.').collect();
    let [major, minor, patch] = parts.as_slice() else {
        return Err("Expected a stable major.minor.patch release".into());
    };
    let number = |s: &str| {
        if s.is_empty()
            || !s.bytes().all(|b| b.is_ascii_digit())
            || (s.len() > 1 && s.starts_with('0'))
        {
            return Err("Invalid release version");
        }
        s.parse::<u64>().map_err(|_| "Invalid release version")
    };
    Ok([number(major)?, number(minor)?, number(patch)?])
}

fn download(url: &str, path: &Path, limit: &str) -> Result<(), String> {
    let status = Command::new("curl")
        // Disable local curl configuration for the update transaction.
        .args([
            "-q",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "10",
            "--max-time",
            "90",
            "--max-filesize",
            limit,
            "--output",
        ])
        .arg(path)
        .arg(url)
        .status()
        .map_err(|e| format!("Could not run curl: {e}"))?;
    if !status.success() {
        return Err("Could not download a stable Devagatchi release from GitHub".into());
    }
    Ok(())
}

fn checksum(path: &Path) -> Result<String, String> {
    let output = if env::consts::OS == "macos" {
        Command::new("shasum")
            .args(["-a", "256"])
            .arg(path)
            .output()
    } else {
        Command::new("sha256sum").arg(path).output()
    }
    .map_err(|e| format!("Could not run the SHA-256 checksum tool: {e}"))?;
    if !output.status.success() {
        return Err("Could not calculate the release checksum".into());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout
        .split_whitespace()
        .next()
        .map(str::to_owned)
        .ok_or("Missing SHA-256 checksum".into())
}

pub fn update() -> Result<Option<PathBuf>, String> {
    let managed = Managed::paths()?;
    if !managed.owned()? || !managed.is_running(&executable()?) {
        return Err("This copy is not managed by Devagatchi. Run `devagatchi install` once, then use the installed path it prints.".into());
    }
    let _guard = managed.lock()?;
    if !managed.owned()? || !managed.bin.is_file() {
        return Err("Devagatchi was removed during the update. Run install again.".into());
    }
    let asset = match (env::consts::OS, env::consts::ARCH) {
        (os @ ("linux" | "macos"), arch @ ("aarch64" | "x86_64")) => {
            format!("devagatchi-{os}-{arch}")
        }
        _ => return Err("Prebuilt releases are unavailable for this platform".into()),
    };
    let stage = Staging::new(managed.bin.parent().unwrap())?;
    let version_file = stage.0.join("version.txt");
    download(
        &format!("{RELEASES}/latest/download/version.txt"),
        &version_file,
        "1024",
    )?;
    let tag = fs::read_to_string(version_file).map_err(|e| e.to_string())?;
    let version = tag
        .trim()
        .strip_prefix('v')
        .ok_or("Invalid release version file")?;
    if stable_version(version)? <= stable_version(VERSION)? {
        println!("Devagatchi {VERSION} is up to date.");
        return Ok(None);
    }
    let base = format!("{RELEASES}/download/v{version}/{asset}");
    let candidate = stage.0.join("devagatchi");
    let hash_file = stage.0.join("release.sha256");
    download(&format!("{base}.sha256"), &hash_file, "1024")?;
    download(&base, &candidate, "33554432")?;
    let manifest = fs::read_to_string(hash_file).map_err(|e| e.to_string())?;
    let expected = manifest
        .split_whitespace()
        .next()
        .ok_or("Missing release checksum")?;
    if expected.len() != 64
        || !expected.bytes().all(|b| b.is_ascii_hexdigit())
        || !expected.eq_ignore_ascii_case(&checksum(&candidate)?)
    {
        return Err("Release checksum did not match. The current executable was kept.".into());
    }
    make_executable(&candidate)?;
    let output = Command::new(&candidate)
        .arg("--version")
        .output()
        .map_err(|e| format!("Could not start the downloaded release: {e}"))?;
    if !output.status.success()
        || String::from_utf8_lossy(&output.stdout).trim() != format!("devagatchi {version}")
    {
        return Err("Downloaded executable did not report the expected version".into());
    }
    state::reject_symlink(&managed.bin)?;
    fs::rename(candidate, &managed.bin).map_err(|e| e.to_string())?;
    println!("Updated Devagatchi to {version}.");
    Ok(Some(managed.bin))
}

pub enum Uninstaller {
    Managed {
        bin: PathBuf,
        marker: PathBuf,
        _guard: Guard,
    },
    Cargo(PathBuf),
}

impl Uninstaller {
    pub fn detect() -> Result<Self, String> {
        let managed = Managed::paths()?;
        let exe = executable()?;
        if managed.is_running(&exe) {
            let guard = managed.lock()?;
            if managed.owned()? {
                return Ok(Self::Managed {
                    bin: managed.bin,
                    marker: managed.marker,
                    _guard: guard,
                });
            }
        }
        if let Some(root) = exe
            .parent()
            .filter(|p| p.ends_with("bin"))
            .and_then(Path::parent)
        {
            if root.join(".crates.toml").is_file() {
                let listed = Command::new("cargo")
                    .args(["install", "--list", "--root"])
                    .arg(root)
                    .output();
                if listed.is_ok_and(|o| {
                    o.status.success()
                        && String::from_utf8_lossy(&o.stdout)
                            .lines()
                            .any(|line| line.starts_with("devagatchi v") && line.ends_with(':'))
                }) {
                    return Ok(Self::Cargo(root.into()));
                }
            }
        }
        Err("This copy is outside a managed or Cargo install. Use the installer or package manager that placed it here.".into())
    }

    pub fn remove(self) -> Result<(), String> {
        match self {
            Self::Managed {
                bin,
                marker,
                _guard,
            } => {
                state::reject_symlink(&bin)?;
                fs::remove_file(bin).map_err(|e| e.to_string())?;
                fs::remove_file(marker).map_err(|e| e.to_string())
            }
            Self::Cargo(root) => {
                let status = Command::new("cargo")
                    .args(["uninstall", "--root"])
                    .arg(root)
                    .arg("devagatchi")
                    .status()
                    .map_err(|e| format!("Could not run Cargo: {e}"))?;
                if status.success() {
                    Ok(())
                } else {
                    Err("Cargo could not uninstall Devagatchi".into())
                }
            }
        }
    }
}
