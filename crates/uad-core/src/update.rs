use serde::Deserialize;

#[cfg(feature = "self-update")]
use {
    crate::utils::NAME,
    log::{debug, error},
    retry::{OperationResult, delay::Fibonacci, retry},
    sha2::{Digest, Sha256},
    std::fs,
    std::io::{self, Read, Write},
    std::path::Path,
    std::path::PathBuf,
    std::time::Duration,
};

#[derive(Debug, Deserialize, Clone)]
pub struct Release {
    pub tag_name: String,
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct ReleaseAsset {
    pub name: String,
    #[serde(rename = "browser_download_url")]
    pub download_url: String,
}

#[derive(Default, Debug, Clone)]
pub struct SelfUpdateState {
    pub latest_release: Option<Release>,
    pub status: SelfUpdateStatus,
}

impl SelfUpdateState {
    #[must_use]
    pub fn available_release(&self) -> Option<&Release> {
        self.latest_release
            .as_ref()
            .filter(|_| self.status != SelfUpdateStatus::Updating)
    }
}

#[derive(Default, Debug, PartialEq, Eq, Clone)]
pub enum SelfUpdateStatus {
    Updating,
    #[default]
    Checking,
    Done,
    Failed,
}

impl std::fmt::Display for SelfUpdateStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            Self::Checking => "Checking updates...",
            Self::Updating => "Updating...",
            Self::Failed => "Failed to check update!",
            Self::Done => "Done",
        };
        write!(f, "{s}")
    }
}

// Published app releases use stable major.minor.patch tags. Ignore other tags.
#[cfg(any(feature = "self-update", test))]
fn parse_release_version(tag: &str) -> Option<(u64, u64, u64)> {
    let mut parts = tag.strip_prefix('v').unwrap_or(tag).split('.');
    let mut next = || {
        let part = parts.next()?;
        if part.is_empty()
            || !part.bytes().all(|b| b.is_ascii_digit())
            || (part.len() > 1 && part.starts_with('0'))
        {
            return None;
        }
        part.parse().ok()
    };
    let version = (next()?, next()?, next()?);
    parts.next().is_none().then_some(version)
}

#[cfg(any(feature = "self-update", test))]
fn is_newer_release(release: &str, current: &str) -> bool {
    match (
        parse_release_version(release),
        parse_release_version(current),
    ) {
        (Some(release), Some(current)) => release > current,
        _ => false,
    }
}

/// Require HTTPS and bound connection setup and stalled reads.
#[cfg(feature = "self-update")]
fn update_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(true)
        .timeout_resolve(Some(Duration::from_secs(15)))
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        // Allow slow downloads to continue while reads make progress.
        .timeout_per_read(Some(Duration::from_secs(30)))
        .timeout_per_write(Some(Duration::from_secs(30)))
        .build()
        .into()
}

#[cfg(feature = "self-update")]
fn parse_checksum(content: &str, asset_name: &str) -> Result<[u8; 32], String> {
    let line = content.trim_end_matches(['\r', '\n']);
    let (hash, filename) = line
        .split_once("  ")
        .or_else(|| line.split_once(" *"))
        .ok_or("Invalid checksum file")?;
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) || filename != asset_name {
        return Err("Invalid checksum or asset name".to_string());
    }
    let mut bytes = [0; 32];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hash[i * 2..i * 2 + 2], 16).map_err(|e| e.to_string())?;
    }
    Ok(bytes)
}

#[cfg(feature = "self-update")]
fn download_verified_asset(
    agent: &ureq::Agent,
    release: &Release,
    asset: &ReleaseAsset,
    destination: &Path,
) -> Result<(), String> {
    // These names are produced by build_artifacts.yml.
    let suffix = if Path::new(&asset.name)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        "-checksum.txt"
    } else {
        "-checksum"
    };
    let checksum_name = format!("{}{suffix}", asset.name);
    let checksum_asset = release
        .assets
        .iter()
        .find(|a| a.name == checksum_name)
        .ok_or_else(|| format!("Release has no checksum file {checksum_name}"))?;
    let checksum = agent
        .get(&checksum_asset.download_url)
        .config()
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .with_config()
        .limit(4096)
        .read_to_string()
        .map_err(|e| e.to_string())?;
    let expected = parse_checksum(&checksum, &asset.name)?;

    debug!("Downloading {}", asset.download_url);
    let mut response = agent
        .get(&asset.download_url)
        .call()
        .map_err(|e| e.to_string())?;
    let mut reader = response.body_mut().as_reader();
    let mut file = fs::File::create_new(destination).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 8192];
    loop {
        let count = reader.read(&mut buffer).map_err(|e| e.to_string())?;
        if count == 0 {
            break;
        }
        file.write_all(&buffer[..count])
            .map_err(|e| e.to_string())?;
        hasher.update(&buffer[..count]);
    }
    if hasher.finalize().as_slice() != expected {
        return Err(format!("Checksum mismatch for {}", asset.name));
    }
    Ok(())
}

/// Keep the executable locked until relaunch or rollback finishes.
#[cfg(feature = "self-update")]
#[derive(Debug)]
pub struct PendingUpdate {
    executable: PathBuf,
    staging: StagingDir,
}

#[cfg(feature = "self-update")]
impl PendingUpdate {
    fn lock(current: &Path) -> Result<Self, String> {
        // On Linux current_exe() can follow the old executable into its backup
        // while another instance is installing an update.
        if current
            .extension()
            .is_some_and(|ext| ext == "uad-ng-backup")
        {
            return Err("Cannot update a backup executable".into());
        }
        // After cleanup, an older instance can still see the deleted backup path.
        if !current
            .try_exists()
            .map_err(|e| format!("Cannot inspect {}: {e}", current.display()))?
        {
            return Err("Executable moved or replaced. Restart UAD-ng before updating.".into());
        }
        let mut name = std::ffi::OsString::from(".");
        name.push(current.file_name().ok_or("Executable has no file name")?);
        let base = current.with_file_name(name);
        // The executable itself changes during replacement. Keep a stable lock
        // file so competing processes always lock the same file, even after exit.
        let lock_path = base.with_added_extension("uad-ng-lock");
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .or_else(|e| {
                // A previous update may have created the lock under another account.
                if e.kind() == io::ErrorKind::PermissionDenied {
                    fs::File::open(&lock_path).map_err(|_| e)
                } else {
                    Err(e)
                }
            })
            .map_err(|e| format!("Cannot open update lock {}: {e}", lock_path.display()))?;
        lock.try_lock().map_err(|error| match error {
            fs::TryLockError::WouldBlock => "An update is already in progress".to_owned(),
            fs::TryLockError::Error(e) => format!("Cannot lock executable for update: {e}"),
        })?;
        let base = base.with_added_extension("uad-ng-update");
        // One retry budget for the whole preparation, including any deferred
        // Windows cleanup. Drop must never wait for a virus scanner.
        let path = retry_permission_denied(|| StagingDir::prepare(&base)).map_err(|e| {
            unlock(&lock);
            format!("Cannot prepare update directory {}: {e}", base.display())
        })?;
        Ok(Self {
            executable: current.to_owned(),
            staging: StagingDir { path, lock },
        })
    }

    fn backup(&self) -> PathBuf {
        self.staging.path.join(StagingDir::BACKUP)
    }

    fn replace_executable(&self, downloaded: &Path) -> Result<(), String> {
        // The staging directory was created exclusively for this install.
        rename(&self.executable, self.backup())?;
        rename(downloaded, &self.executable).map_err(|e| self.rollback(e))
    }

    fn rollback(&self, error: String) -> String {
        let backup = self.backup();
        match rename(&backup, &self.executable) {
            Ok(()) => error,
            Err(e) => format!(
                "{error}; could not restore executable: {e}. Original saved at {}",
                backup.display()
            ),
        }
    }

    /// Hold the update lock until the replacement starts or rollback finishes.
    pub fn relaunch(self) -> Result<(), String> {
        self.relaunch_with(cfg!(windows), |executable| {
            std::process::Command::new(executable)
                .args(std::env::args_os().skip(1))
                .spawn()
                .map(|_| ())
        })
    }

    fn relaunch_with(
        self,
        defer_cleanup: bool,
        launch: impl FnOnce(&Path) -> io::Result<()>,
    ) -> Result<(), String> {
        launch(&self.executable).map_err(|e| self.rollback(e.to_string()))?;

        // Windows keeps the running image open. Defer its removal, or retry
        // on the next update if immediate cleanup failed elsewhere.
        let backup = self.backup();
        if (defer_cleanup || retry_permission_denied(|| fs::remove_file(&backup)).is_err())
            && let Err(e) = self.staging.mark_complete()
        {
            log::warn!("Could not retire backup {}: {e}", backup.display());
        }
        Ok(())
    }
}

#[cfg(feature = "self-update")]
fn unlock(lock: &fs::File) {
    // A concurrently spawned child can briefly inherit the file descriptor.
    // Closing our copy alone would leave the lock held until exec.
    if let Err(e) = lock.unlock() {
        log::warn!("Cannot release update lock: {e}");
    }
}

#[cfg(feature = "self-update")]
#[derive(Debug)]
struct StagingDir {
    path: PathBuf,
    lock: fs::File,
}

#[cfg(feature = "self-update")]
impl StagingDir {
    const MARKER: &str = ".uad-ng-staging";
    const COMPLETE: &str = ".uad-ng-complete";
    const BACKUP: &str = "original.uad-ng-backup";

    fn mark_complete(&self) -> Result<(), String> {
        rename(self.path.join(Self::MARKER), self.path.join(Self::COMPLETE))
    }

    fn prepare(base: &Path) -> io::Result<PathBuf> {
        let mut path = base.to_owned();
        let mut slot = 1;
        // An interrupted relaunch can leave the only working copy here.
        // Keep it in place and use another directory under the same lock.
        while let Some(backup) = Self::cleanup(&path, true)? {
            log::warn!("Keeping unrecovered original at {}", backup.display());
            path = base.with_added_extension(slot.to_string());
            slot += 1;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&path)?;
        }
        #[cfg(not(unix))]
        fs::create_dir(&path)?;
        fs::File::create_new(path.join(Self::MARKER))?;
        Ok(path)
    }

    fn remove_if_present(path: &Path) -> io::Result<()> {
        match fs::remove_file(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    fn file_type(path: &Path) -> io::Result<Option<fs::FileType>> {
        match path.symlink_metadata() {
            Ok(metadata) => Ok(Some(metadata.file_type())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn cleanup(path: &Path, reclaim_completed: bool) -> io::Result<Option<PathBuf>> {
        if !Self::file_type(path)?.is_some_and(|ty| ty.is_dir()) {
            return Ok(None);
        }
        let complete = path.join(Self::COMPLETE);
        let backup = path.join(Self::BACKUP);
        let marker = if Self::file_type(&complete)?.is_some_and(|ty| ty.is_file()) {
            if !reclaim_completed {
                return Ok(None);
            }
            Self::remove_if_present(&backup)?;
            complete
        } else {
            path.join(Self::MARKER)
        };
        if Self::file_type(&marker)?.is_some_and(|ty| ty.is_file()) {
            // Keep the marker until both files are gone so cleanup can be retried.
            for name in ["download", "executable"] {
                Self::remove_if_present(&path.join(name))?;
            }
            if Self::file_type(&backup)?.is_some() {
                return Ok(Some(backup));
            }
            fs::remove_file(marker)?;
        }
        fs::remove_dir(path)?;
        Ok(None)
    }
}

#[cfg(feature = "self-update")]
impl Drop for StagingDir {
    fn drop(&mut self) {
        if let Err(e) = Self::cleanup(&self.path, false) {
            log::warn!("Cannot clean update directory {}: {e}", self.path.display());
        }
        unlock(&self.lock);
    }
}

/// Download and install the release, keeping the original available for rollback.
#[cfg(feature = "self-update")]
#[allow(clippy::unused_async, reason = "Called by an Iced task")]
pub async fn download_update_to_temp_file(
    bin_name: &str,
    release: Release,
) -> Result<PendingUpdate, ()> {
    let current_bin_path =
        std::env::current_exe().map_err(|e| error!("Cannot locate the {NAME} executable: {e}"))?;
    install_update(&current_bin_path, bin_name, &release, &update_agent())
        .map_err(|e| error!("Couldn't update {NAME}: {e}"))
}

#[cfg(feature = "self-update")]
fn install_update(
    current: &Path,
    bin_name: &str,
    release: &Release,
    agent: &ureq::Agent,
) -> Result<PendingUpdate, String> {
    let update = PendingUpdate::lock(current)?;
    let staging = &update.staging;
    let asset_name = if cfg!(target_os = "windows") {
        bin_name.to_string()
    } else {
        format!("{bin_name}.tar.gz")
    };
    let asset = release
        .assets
        .iter()
        .find(|a| a.name == asset_name)
        .ok_or_else(|| format!("Release has no asset {asset_name}"))?;
    let downloaded = staging.path.join("download");
    download_verified_asset(agent, release, asset, &downloaded)?;

    #[cfg(target_os = "windows")]
    let executable = downloaded;
    #[cfg(not(target_os = "windows"))]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        let executable = staging.path.join("executable");
        extract_binary_from_tar(&downloaded, &executable, bin_name).map_err(|e| e.to_string())?;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
        executable
    };
    if fs::metadata(&executable).map_err(|e| e.to_string())?.len() == 0 {
        return Err("Downloaded executable is empty".to_string());
    }
    update.replace_executable(&executable)?;
    Ok(update)
}

#[cfg(not(feature = "self-update"))]
pub fn get_latest_release() -> Result<Option<Release>, ()> {
    Ok(None)
}

#[cfg(feature = "self-update")]
pub fn get_latest_release() -> Result<Option<Release>, ()> {
    debug!("Checking for {NAME} update");

    if let Ok(mut res) = update_agent().get("https://api.github.com/repos/Universal-Debloater-Alliance/universal-android-debloater-next-generation/releases/latest")
        .config().timeout_global(Some(Duration::from_secs(30))).build()
        .call() {
        let release: Release = res.body_mut().read_json().map_err(|_| ())?;
        if is_newer_release(&release.tag_name, env!("CARGO_PKG_VERSION")) {
            Ok(Some(release))
        } else {
            Ok(None)
        }
    } else {
        debug!("Failed to check {NAME} update");
        Err(())
    }
}

/// Extracts the binary from a `tar.gz` archive to `temp_file` path
#[cfg(feature = "self-update")]
#[cfg(not(target_os = "windows"))]
fn extract_binary_from_tar(
    archive_path: &Path,
    temp_file: &Path,
    bin_name: &str,
) -> io::Result<()> {
    use flate2::read::MultiGzDecoder;
    use std::fs::File;
    use tar::Archive;
    let mut archive = Archive::new(MultiGzDecoder::new(File::open(archive_path)?));
    // A concatenated tar can contain another executable after the end blocks.
    archive.set_ignore_zeros(true);

    let mut found = false;

    for file in archive.entries()? {
        let mut file = file?;

        if file.path()?.as_ref() == Path::new(bin_name) {
            if found || !file.header().entry_type().is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Invalid executable entry",
                ));
            }
            let mut output = File::create_new(temp_file)?;
            io::copy(&mut file, &mut output)?;
            found = true;
        }
    }
    // Read through the gzip trailer so truncated or corrupt archives fail too.
    let mut decoder = archive.into_inner();
    io::copy(&mut decoder, &mut io::sink())?;
    if found {
        Ok(())
    } else {
        Err(io::ErrorKind::NotFound.into())
    }
}

/// Hardcoded binary names for each compilation target
/// that gets published to the GitHub Release
#[cfg(feature = "self-update")]
pub const BIN_NAME: &str = {
    #[cfg(all(target_os = "windows", not(target_arch = "aarch64")))]
    {
        "uad-ng-windows.exe"
    }

    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        "uad-ng-windows-arm64.exe"
    }

    #[cfg(all(target_os = "macos", any(target_arch = "x86_64", target_arch = "x86")))]
    {
        "uad-ng-macos-intel"
    }

    #[cfg(all(target_os = "macos", any(target_arch = "arm", target_arch = "aarch64")))]
    {
        "uad-ng-macos"
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        "uad-ng-linux"
    }
};

/// Retry permission errors for ~30 seconds to allow virus scanners to release files.
#[cfg(feature = "self-update")]
fn retry_permission_denied<T>(mut operation: impl FnMut() -> io::Result<T>) -> Result<T, String> {
    // 21 Fibonacci steps starting at 1 ms is ~28 seconds total
    // See https://github.com/rust-lang/rustup/pull/1873 where this was used by Rustup to work around
    // virus scanning file locks
    retry(Fibonacci::from_millis(1).take(21), || match operation() {
        Ok(value) => OperationResult::Ok(value),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => OperationResult::Retry(e),
        Err(e) => OperationResult::Err(e),
    })
    .map_err(|e| e.to_string())
}

#[cfg(feature = "self-update")]
fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> Result<(), String> {
    retry_permission_denied(|| fs::rename(&from, &to))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_versions_compare_numerically() {
        for (release, current) in [
            ("v1.10.0", "1.9.0"),
            ("1.3.10", "1.3.9"),
            ("v2.0.0", "1.99.99"),
        ] {
            assert!(is_newer_release(release, current));
            assert!(!is_newer_release(current, release));
        }
        assert!(!is_newer_release("v1.3.1", "1.3.1"));
    }

    #[test]
    fn malformed_and_prerelease_tags_are_ignored() {
        for tag in [
            "",
            "dev-build",
            "v1.3",
            "v1.3.1.4",
            "v2.0.0-rc.1",
            "v+2.0.0",
            "v02.0.0",
            "v18446744073709551616.0.0",
        ] {
            assert!(parse_release_version(tag).is_none(), "accepted {tag}");
        }
        assert!(!is_newer_release("v2.0.0", "invalid"));
    }
}

#[cfg(all(test, feature = "self-update"))]
mod download_tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    use std::thread;
    use std::time::Instant;

    const BIN: &str = "uad-ng-test.exe";
    const ASSET: &str = if cfg!(target_os = "windows") {
        BIN
    } else {
        "uad-ng-test.exe.tar.gz"
    };
    const ABC_HASH: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn only_permission_denied_is_retried() {
        let mut attempts = 0;
        let recovered = retry_permission_denied(|| {
            attempts += 1;
            if attempts <= 2 {
                Err(io::ErrorKind::PermissionDenied.into())
            } else {
                Ok(attempts)
            }
        });
        assert_eq!(recovered.unwrap(), 3);

        attempts = 0;
        let missing = retry_permission_denied(|| {
            attempts += 1;
            if attempts == 1 {
                Err(io::ErrorKind::NotFound.into())
            } else {
                Ok(())
            }
        });
        assert!(missing.is_err());
        assert_eq!(attempts, 1);
    }

    #[test]
    fn staging_propagates_metadata_errors_other_than_not_found() {
        // An embedded NUL fails even for privileged test runners.
        let invalid = Path::new("staging\0");
        let error = StagingDir::cleanup(invalid, true).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[cfg(unix)]
    #[test]
    fn staging_directory_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, current) = original_executable();
        let update = PendingUpdate::lock(&current).unwrap();
        let mode = fs::metadata(&update.staging.path)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[test]
    fn retry_cleans_only_its_own_interrupted_download() {
        let (dir, current) = original_executable();
        let other = dir.path().join("other.exe");
        fs::write(&other, b"other").unwrap();
        let active = PendingUpdate::lock(&other).unwrap();
        let active_download = active.staging.path.join("download");
        fs::write(&active_download, b"running").unwrap();

        let stale = dir.path().join(format!(".{BIN}.uad-ng-update"));
        StagingDir::prepare(&stale).unwrap();
        fs::write(stale.join("download"), b"partial").unwrap();
        fs::write(stale.join("executable"), b"partial").unwrap();

        let retry = PendingUpdate::lock(&current).unwrap();
        assert_eq!(retry.staging.path, stale);
        assert!(!stale.join("download").exists());
        assert!(!stale.join("executable").exists());
        assert_eq!(fs::read(active_download).unwrap(), b"running");
        drop(retry);
        assert!(!stale.exists());
    }

    #[test]
    fn dropping_an_installed_update_preserves_the_original_across_retries() {
        let (_dir, current) = original_executable();
        let mut saved = Vec::new();
        for replacement in [b"first".as_slice(), b"second"] {
            let update = PendingUpdate::lock(&current).unwrap();
            saved.push((update.backup(), fs::read(&current).unwrap()));
            let download = update.staging.path.join("download");
            fs::write(&download, replacement).unwrap();
            update.replace_executable(&download).unwrap();
            // The GUI exits before handling the relaunch message.
            drop(update);
        }
        let next = PendingUpdate::lock(&current).unwrap();
        assert_eq!(fs::read(&current).unwrap(), b"second");
        for (backup, contents) in saved {
            assert_ne!(backup, next.backup());
            assert_eq!(fs::read(backup).unwrap(), contents);
        }
    }

    #[test]
    fn failed_cleanup_keeps_the_marker_for_retry() {
        let (_dir, current) = original_executable();
        let update = PendingUpdate::lock(&current).unwrap();
        let path = update.staging.path.clone();
        // A directory makes remove_file fail even on privileged test runners.
        fs::create_dir(path.join("download")).unwrap();
        fs::write(path.join("executable"), b"partial").unwrap();
        drop(update);
        assert!(path.join(StagingDir::MARKER).is_file());

        fs::remove_dir(path.join("download")).unwrap();
        let retry = PendingUpdate::lock(&current).unwrap();
        assert!(!retry.staging.path.join("executable").exists());
    }

    #[test]
    fn staging_leaves_unmarked_directories_alone() {
        let (dir, current) = original_executable();
        let path = dir.path().join(format!(".{BIN}.uad-ng-update"));
        fs::create_dir(&path).unwrap();
        fs::write(path.join("download"), b"unrelated").unwrap();
        let error = PendingUpdate::lock(&current).unwrap_err();
        assert!(error.contains(&path.display().to_string()));
        assert_eq!(fs::read(path.join("download")).unwrap(), b"unrelated");
    }

    #[cfg(unix)]
    #[test]
    fn staging_does_not_follow_directory_or_marker_symlinks() {
        use std::os::unix::fs::symlink;
        let (dir, current) = original_executable();
        let path = dir.path().join(format!(".{BIN}.uad-ng-update"));
        let target = dir.path().join("other");
        StagingDir::prepare(&target).unwrap();
        fs::write(target.join("download"), b"other").unwrap();
        symlink(&target, &path).unwrap();
        assert!(PendingUpdate::lock(&current).is_err());
        assert_eq!(fs::read(target.join("download")).unwrap(), b"other");

        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        for (marker, file) in [
            (StagingDir::MARKER, "download"),
            (StagingDir::COMPLETE, StagingDir::BACKUP),
        ] {
            symlink(target.join(StagingDir::MARKER), path.join(marker)).unwrap();
            fs::write(path.join(file), b"unrelated").unwrap();
            assert!(PendingUpdate::lock(&current).is_err());
            assert_eq!(fs::read(path.join(file)).unwrap(), b"unrelated");
            fs::remove_file(path.join(marker)).unwrap();
        }
    }

    fn response(body: &[u8]) -> Vec<u8> {
        response_with_length(body, body.len())
    }

    fn response_with_length(body: &[u8], length: usize) -> Vec<u8> {
        let mut response =
            format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n")
                .into_bytes();
        response.extend(body);
        response
    }

    fn accept_request(listener: &TcpListener, timeout: Duration) -> io::Result<TcpStream> {
        listener.set_nonblocking(true)?;
        let deadline = Instant::now() + timeout;
        loop {
            match listener.accept() {
                Ok((socket, _)) => {
                    // Some platforms inherit nonblocking mode from the listener.
                    socket.set_nonblocking(false)?;
                    return Ok(socket);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                Err(e) => return Err(e),
            }
        }
    }

    #[test]
    fn missing_asset_request_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let _client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        accept_request(&listener, Duration::from_secs(5)).unwrap();
        let error = accept_request(&listener, Duration::from_millis(20)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    fn serve(responses: Vec<Vec<u8>>, stall: bool) -> (Release, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            for response in responses {
                let mut socket = accept_request(&listener, Duration::from_secs(5))
                    .expect("missing update request");
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") {
                    socket.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                if stall && request.starts_with(b"GET /asset ") {
                    // Delay the last byte of an otherwise valid download. Without
                    // the read timeout the update would succeed.
                    let (last, rest) = response.split_last().unwrap();
                    socket.write_all(rest).unwrap();
                    thread::sleep(Duration::from_millis(300));
                    let _ = socket.write_all(&[*last]);
                } else {
                    socket.write_all(&response).unwrap();
                }
            }
        });
        let suffix = if cfg!(target_os = "windows") {
            "-checksum.txt"
        } else {
            "-checksum"
        };
        (
            Release {
                tag_name: "v2.0.0".into(),
                assets: vec![
                    ReleaseAsset {
                        name: ASSET.to_owned(),
                        download_url: format!("http://{address}/asset"),
                    },
                    ReleaseAsset {
                        name: format!("{ASSET}{suffix}"),
                        download_url: format!("http://{address}/checksum"),
                    },
                ],
            },
            server,
        )
    }

    fn checksum(body: &[u8]) -> Vec<u8> {
        use std::fmt::Write as _;
        let mut hash = String::new();
        for byte in Sha256::digest(body) {
            write!(hash, "{byte:02x}").unwrap();
        }
        format!("{hash}  {ASSET}\n").into_bytes()
    }

    fn test_agent() -> ureq::Agent {
        ureq::Agent::config_builder()
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .into()
    }

    fn original_executable() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join(BIN);
        fs::write(&current, b"original").unwrap();
        (dir, current)
    }

    fn assert_original_intact(current: &Path) {
        assert_eq!(fs::read(current).unwrap(), b"original");
        // Only the executable and its reusable lock file should remain.
        assert_eq!(fs::read_dir(current.parent().unwrap()).unwrap().count(), 2);
        PendingUpdate::lock(current).unwrap();
    }

    #[test]
    fn checksum_requires_the_expected_filename_and_one_valid_hash() {
        for separator in ["  ", " *"] {
            assert_eq!(
                parse_checksum(
                    &format!("{}{separator}{BIN}\r\n", ABC_HASH.to_uppercase()),
                    BIN
                )
                .unwrap()
                .as_slice(),
                Sha256::digest(b"abc").as_slice()
            );
        }
        for content in [
            String::new(),
            format!("{ABC_HASH}  other"),
            format!("{ABC_HASH}  {BIN}\n{ABC_HASH}  {BIN}"),
            format!("{}  {BIN}", "g".repeat(64)),
            format!("1234  {BIN}"),
        ] {
            assert!(parse_checksum(&content, BIN).is_err());
        }
    }

    fn rejected_download(digest: &[u8], asset: Vec<u8>) -> String {
        let (_dir, current) = original_executable();
        let (release, server) = serve(vec![response(digest), asset], false);
        let error = install_update(&current, BIN, &release, &test_agent()).unwrap_err();
        server.join().unwrap();
        assert_original_intact(&current);
        error
    }

    #[test]
    fn wrong_checksum_rejects_a_valid_release() {
        let error = rejected_download(&checksum(b"different"), response(&release_asset()));
        assert_eq!(error, format!("Checksum mismatch for {ASSET}"));
    }

    #[test]
    fn stalled_asset_hits_the_read_timeout() {
        assert!(update_agent().config().timeout_per_read().is_some());
        let (_dir, current) = original_executable();
        let asset = release_asset();
        let (release, server) = serve(vec![response(&checksum(&asset)), response(&asset)], true);
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .timeout_per_read(Some(Duration::from_millis(100)))
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .into();
        let error = install_update(&current, BIN, &release, &agent).unwrap_err();
        server.join().unwrap();
        assert_eq!(
            error,
            ureq::Error::Timeout(ureq::Timeout::PerRead).to_string()
        );
        assert_original_intact(&current);
    }

    #[test]
    fn truncated_download_is_rejected_even_with_a_valid_checksum() {
        let asset = release_asset();
        let truncated = response_with_length(&asset, asset.len() + 1);
        rejected_download(&checksum(&asset), truncated);
    }

    #[test]
    fn missing_asset_leaves_the_executable_unchanged() {
        let missing = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n";
        rejected_download(&checksum(b"abc"), missing.to_vec());
    }

    #[test]
    fn missing_or_malformed_checksums_cannot_replace_the_executable() {
        let (_dir, current) = original_executable();
        let (mut release, server) = serve(vec![response(b"invalid")], false);
        assert!(install_update(&current, BIN, &release, &test_agent()).is_err());
        server.join().unwrap();
        release.assets.pop();
        assert!(install_update(&current, BIN, &release, &test_agent()).is_err());
        assert_original_intact(&current);
    }

    #[test]
    fn production_client_rejects_plain_http() {
        assert!(matches!(
            update_agent().get("http://127.0.0.1/asset").call(),
            Err(ureq::Error::RequireHttpsOnly(_))
        ));
    }

    #[test]
    fn failed_installation_restores_the_original() {
        let (dir, current) = original_executable();
        let update = PendingUpdate::lock(&current).unwrap();
        assert!(
            update
                .replace_executable(&dir.path().join("missing"))
                .is_err()
        );
        drop(update);
        assert_original_intact(&current);
    }

    #[test]
    fn missing_executable_leaves_no_update_lock() {
        let dir = tempfile::tempdir().unwrap();
        let stale = dir.path().join(".uad.uad-ng-backup (deleted)");
        assert!(PendingUpdate::lock(&stale).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn unwritable_directory_reports_the_original_lock_error() {
        use std::os::unix::fs::PermissionsExt;

        let (dir, current) = original_executable();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o555)).unwrap();
        let create = fs::File::create_new(dir.path().join("probe"));
        let result = PendingUpdate::lock(&current);
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        // Privileged test runners may still be able to create files.
        if let Err(error) = create {
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
            assert!(result.unwrap_err().ends_with(&error.to_string()));
        }
    }

    #[test]
    fn read_only_update_lock_still_excludes_other_instances() {
        let (dir, current) = original_executable();
        let lock = dir.path().join(format!(".{BIN}.uad-ng-lock"));
        fs::write(&lock, b"").unwrap();
        let original = fs::metadata(&lock).unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&lock, readonly).unwrap();

        let update = PendingUpdate::lock(&current).unwrap();
        assert_eq!(
            PendingUpdate::lock(&current).unwrap_err(),
            "An update is already in progress"
        );
        drop(update);
        PendingUpdate::lock(&current).unwrap();
        fs::set_permissions(lock, original).unwrap();
    }

    #[test]
    fn updates_in_the_same_directory_roll_back_independently() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("uad.stable");
        let second = dir.path().join("uad.test");
        let download = dir.path().join("download");
        fs::write(&first, b"stable").unwrap();
        fs::write(&second, b"test").unwrap();
        let a = PendingUpdate::lock(&first).unwrap();
        fs::write(&download, b"new stable").unwrap();
        a.replace_executable(&download).unwrap();
        let b = PendingUpdate::lock(&second).unwrap();
        fs::write(&download, b"new test").unwrap();
        b.replace_executable(&download).unwrap();

        assert!(PendingUpdate::lock(&a.backup()).is_err());
        rename(a.backup(), &a.executable).unwrap();
        rename(b.backup(), &b.executable).unwrap();
        assert_eq!(fs::read(first).unwrap(), b"stable");
        assert_eq!(fs::read(second).unwrap(), b"test");
    }

    #[cfg(not(target_os = "windows"))]
    fn archive(entries: &[(&str, tar::EntryType, &[u8])]) -> Vec<u8> {
        let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut archive = tar::Builder::new(encoder);
        for (name, kind, bytes) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(*kind);
            header.set_size(bytes.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            archive.append_data(&mut header, name, *bytes).unwrap();
        }
        archive.into_inner().unwrap().finish().unwrap()
    }

    fn release_asset() -> Vec<u8> {
        asset_with_binary(b"new executable")
    }

    fn asset_with_binary(binary: &[u8]) -> Vec<u8> {
        #[cfg(target_os = "windows")]
        let asset = binary.to_vec();
        #[cfg(not(target_os = "windows"))]
        let asset = archive(&[
            ("README", tar::EntryType::Regular, b"notes"),
            (BIN, tar::EntryType::Regular, binary),
        ]);
        asset
    }

    #[test]
    fn empty_executable_is_rejected_after_verification() {
        let asset = asset_with_binary(b"");
        let error = rejected_download(&checksum(&asset), response(&asset));
        assert_eq!(error, "Downloaded executable is empty");
    }

    #[test]
    fn verified_download_replaces_the_executable_and_retains_a_backup() {
        let asset = release_asset();
        let (dir, current) = original_executable();
        let (release, server) = serve(vec![response(&checksum(&asset)), response(&asset)], false);
        let update = install_update(&current, BIN, &release, &test_agent()).unwrap();
        server.join().unwrap();
        assert_eq!(fs::read(&current).unwrap(), b"new executable");
        assert!(matches!(
            install_update(&current, BIN, &release, &test_agent()),
            Err(error) if error == "An update is already in progress"
        ));
        assert_eq!(fs::read(update.backup()).unwrap(), b"original");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&current).unwrap().permissions().mode() & 0o777,
                0o755
            );
        }

        // Exercise deferred cleanup even on systems that can unlink a running image.
        let staging = update.staging.path.clone();
        update
            .relaunch_with(true, |path| {
                assert_eq!(path, current);
                assert!(PendingUpdate::lock(path).is_err());
                Ok(())
            })
            .unwrap();
        assert!(staging.join(StagingDir::COMPLETE).is_file());
        assert_eq!(
            fs::read(staging.join(StagingDir::BACKUP)).unwrap(),
            b"original"
        );
        let newer = dir.path().join("newer");
        fs::write(&newer, b"newer executable").unwrap();
        let next = PendingUpdate::lock(&current).unwrap();
        assert_eq!(next.staging.path, staging);
        assert!(!next.backup().exists());
        next.replace_executable(&newer).unwrap();
        assert_eq!(fs::read(next.backup()).unwrap(), b"new executable");
    }

    #[cfg(unix)]
    #[test]
    fn successful_relaunch_cleans_up_and_unlocks_even_with_a_duplicate_descriptor() {
        let (_dir, current) = original_executable();
        let update = PendingUpdate::lock(&current).unwrap();
        let staging = update.staging.path.clone();
        let inherited = update.staging.lock.try_clone().unwrap();
        let download = staging.join("download");
        fs::write(&download, b"new").unwrap();
        update.replace_executable(&download).unwrap();
        update.relaunch_with(false, |_| Ok(())).unwrap();
        assert!(!staging.exists());
        assert_eq!(fs::read(&current).unwrap(), b"new");
        PendingUpdate::lock(&current).unwrap();
        drop(inherited);
    }

    #[test]
    fn unrelated_backup_survives_install_and_failed_relaunch() {
        let (dir, current) = original_executable();
        let unrelated = dir.path().join(format!(".{BIN}.uad-ng-backup"));
        fs::write(&unrelated, b"unrelated").unwrap();
        let update = PendingUpdate::lock(&current).unwrap();
        let download = update.staging.path.join("download");
        fs::write(&download, b"new").unwrap();
        update.replace_executable(&download).unwrap();
        assert_eq!(fs::read(&unrelated).unwrap(), b"unrelated");
        // Unix refuses to launch the non-executable file. On Windows use a
        // missing file to avoid displaying an invalid application dialog.
        #[cfg(windows)]
        fs::remove_file(&current).unwrap();
        assert!(update.relaunch().is_err());
        assert_eq!(fs::read(&current).unwrap(), b"original");
        assert_eq!(fs::read(unrelated).unwrap(), b"unrelated");
        PendingUpdate::lock(&current).unwrap();
    }

    #[test]
    fn retry_cannot_overwrite_original_after_failed_rollback() {
        let (dir, current) = original_executable();
        let mut update = PendingUpdate::lock(&current).unwrap();
        let backup = update.backup();
        let download = update.staging.path.join("download");
        fs::write(&download, b"broken").unwrap();
        update.replace_executable(&download).unwrap();
        // A nonexistent parent forces both spawn and the rollback rename to fail.
        update.executable = dir.path().join("missing").join(BIN);
        let error = update.relaunch().unwrap_err();
        assert!(error.contains(&backup.display().to_string()));
        let retry = PendingUpdate::lock(&current).unwrap();
        let replacement = retry.staging.path.join("download");
        fs::write(&replacement, b"fixed").unwrap();
        retry.replace_executable(&replacement).unwrap();
        assert_eq!(fs::read(retry.backup()).unwrap(), b"broken");
        assert_eq!(fs::read(backup).unwrap(), b"original");
        assert_eq!(fs::read(current).unwrap(), b"fixed");
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn duplicate_executable_across_gzip_members_is_rejected() {
        let compressed = archive(&[
            (BIN, tar::EntryType::Regular, b"one"),
            (BIN, tar::EntryType::Regular, b"two"),
        ]);
        let mut tar = Vec::new();
        flate2::read::GzDecoder::new(&compressed[..])
            .read_to_end(&mut tar)
            .unwrap();
        // Split at the second header, after one 512-byte header and one data block.
        let mut asset = Vec::new();
        for part in [&tar[..1024], &tar[1024..]] {
            let mut encoder =
                flate2::write::GzEncoder::new(&mut asset, flate2::Compression::fast());
            encoder.write_all(part).unwrap();
            encoder.finish().unwrap();
        }
        assert_eq!(
            rejected_download(&checksum(&asset), response(&asset)),
            "Invalid executable entry"
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn invalid_archives_cannot_replace_the_executable() {
        let valid = archive(&[(BIN, tar::EntryType::Regular, b"new executable")]);
        let cases = [
            Vec::new(),
            b"not an archive".to_vec(),
            [valid.as_slice(), valid.as_slice()].concat(),
            archive(&[("other", tar::EntryType::Regular, b"wrong file")]),
            archive(&[(BIN, tar::EntryType::Symlink, b"")]),
            archive(&[
                (BIN, tar::EntryType::Regular, b"one"),
                (BIN, tar::EntryType::Regular, b"two"),
            ]),
            valid[..valid.len() - 4].to_vec(),
        ];
        for asset in cases {
            rejected_download(&checksum(&asset), response(&asset));
        }
    }
}
