use crate::config::DeviceSettings;
use crate::sync::{CorePackage, Phone, User, apply_pkg_state_commands, profile_access_denied};
use crate::uad_lists::PackageHashMap;
use crate::utils::{DisplayablePath, try_fetch_packages};
use log::{error, info, warn};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

#[derive(Default, Deserialize, Serialize, Debug, Clone, PartialEq, Eq)]
pub struct PhoneBackup {
    pub device_id: String,
    pub users: Vec<UserBackup>,
}

#[derive(Default, Deserialize, Serialize, Debug, Clone, PartialEq, Eq)]
pub struct UserBackup {
    pub id: u16,
    pub packages: Vec<CorePackage>,
}

/// Folder holding the backups of one device.
#[must_use]
pub fn device_backup_dir(backup_dir: &Path, device_id: &str) -> PathBuf {
    // Wireless serials such as `192.168.1.5:5555` are not valid file names on Windows.
    let invalid: &[char] = if cfg!(windows) {
        &['<', '>', ':', '"', '/', '\\', '|', '?', '*']
    } else {
        &['/']
    };
    backup_dir.join(device_id.replace(invalid, "_"))
}

/// Read each profile from the device before saving the snapshot.
pub fn backup_device(
    backup_dir: &Path,
    phone: &Phone,
    definitions: &PackageHashMap,
) -> Result<PathBuf, String> {
    backup_device_and_refresh_users(backup_dir, &mut phone.clone(), definitions)
}

/// Also return the discovered profiles to the GUI for its next inventory read.
pub fn backup_device_and_refresh_users(
    backup_dir: &Path,
    phone: &mut Phone,
    definitions: &PackageHashMap,
) -> Result<PathBuf, String> {
    phone.refresh_users()?;
    write_backup(
        backup_dir,
        phone.user_list.iter().copied(),
        phone.adb_id.clone(),
        |user| {
            let user_id = phone.package_user_id(user.id)?;
            match try_fetch_packages(definitions, &phone.adb_id, user_id) {
                Ok(packages) => Ok(packages),
                Err(error) if user.protected && profile_access_denied(&error) => Ok(Vec::new()),
                Err(error) => Err(format!("Could not read {user}: {error}")),
            }
        },
    )
}

/// Save the package states of every user.
pub fn backup_phone(
    backup_dir: &Path,
    users: Vec<User>,
    device_id: String,
    phone_packages: &[Vec<CorePackage>],
) -> Result<PathBuf, String> {
    write_backup(backup_dir, users, device_id, |user| {
        user.packages(phone_packages).map(<[_]>::to_vec)
    })
}

fn write_backup(
    backup_dir: &Path,
    users: impl IntoIterator<Item = User>,
    device_id: String,
    read_packages: impl Fn(User) -> Result<Vec<CorePackage>, String>,
) -> Result<PathBuf, String> {
    let backup_path = device_backup_dir(backup_dir, &device_id);
    let mut backup = PhoneBackup {
        device_id,
        ..PhoneBackup::default()
    };

    for user in users {
        let packages = read_packages(user)?;
        if packages.is_empty() && !user.protected {
            return Err(format!("The packages of {user} could not be read"));
        }
        backup.users.push(UserBackup {
            id: user.id,
            packages,
        });
    }

    if backup.users.is_empty() {
        return Err("No user was found on the device".to_string());
    }
    let json = serde_json::to_string_pretty(&backup).map_err(|error| error.to_string())?;
    fs::create_dir_all(&backup_path).map_err(|error| error.to_string())?;
    let timestamp = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
    let mut path = backup_path.join(format!("{timestamp}.json"));
    let mut suffix = 1;
    loop {
        match fs::File::create_new(&path) {
            Ok(mut file) => {
                if let Err(error) = file.write_all(json.as_bytes()) {
                    drop(file);
                    let _ = fs::remove_file(&path);
                    return Err(error.to_string());
                }
                return Ok(path);
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                path = backup_path.join(format!("{timestamp}-{suffix}.json"));
                suffix += 1;
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

pub fn list_available_backups(dir: &Path) -> Vec<DisplayablePath> {
    match fs::read_dir(dir) {
        Ok(files) => files
            .filter_map(Result::ok)
            .map(|e| DisplayablePath { path: e.path() })
            .collect::<Vec<_>>(),
        Err(_) => vec![],
    }
}

#[must_use]
pub fn list_available_backup_user(backup: DisplayablePath) -> Vec<User> {
    match fs::read_to_string(backup.path) {
        Ok(data) => match serde_json::from_str::<PhoneBackup>(&data) {
            Ok(phone_backup) => phone_backup
                .users
                .into_iter()
                .map(|u| User {
                    id: u.id,
                    index: 0,
                    protected: false,
                })
                .collect(),
            Err(e) => {
                error!("[BACKUP]: Invalid backup file: {e}");
                vec![]
            }
        },
        Err(e) => {
            error!("[BACKUP]: Selected backup file not found: {e}");
            vec![]
        }
    }
}

#[derive(Debug)]
pub struct BackupPackage {
    pub i_user: usize,
    pub index: usize,
    pub commands: Vec<String>,
}

#[derive(Debug)]
pub struct RestoreResult {
    pub packages: Vec<BackupPackage>,
    pub skipped_count: usize,
}

pub fn restore_backup(
    selected_device: &Phone,
    packages: &[Vec<CorePackage>],
    settings: &DeviceSettings,
) -> Result<RestoreResult, String> {
    match fs::read_to_string(
        settings
            .backup
            .selected
            .as_ref()
            .ok_or("field should be Some type")?
            .path
            .clone(),
    ) {
        Ok(data) => {
            let phone_backup: PhoneBackup = serde_json::from_str(&data)
                .map_err(|e| format!("The selected backup file is not valid: {e}"))?;

            let mut commands = vec![];
            let mut skipped_packages = 0;
            for u in phone_backup.users {
                let i_user = match selected_device.user_list.iter().find(|x| x.id == u.id) {
                    Some(i) => i.index,
                    None => return Err(format!("user {} doesn't exist", u.id)),
                };

                let user_packages = packages
                    .get(i_user)
                    .ok_or_else(|| format!("No package list loaded for user {}", u.id))?;
                for backup_package in &u.packages {
                    // The GUI updates the live device list using this index.
                    let Some((i, package)) = user_packages
                        .iter()
                        .enumerate()
                        .find(|(_, p)| p.name == backup_package.name)
                    else {
                        skipped_packages += 1;
                        warn!(
                            "{} not found for user {} - skipping package during restore",
                            backup_package.name, u.id
                        );
                        continue;
                    };
                    let p_commands = apply_pkg_state_commands(
                        package,
                        backup_package.state,
                        settings
                            .backup
                            .selected_user
                            .ok_or("field should be Some type")?,
                        selected_device,
                    )?;
                    if !p_commands.is_empty() {
                        commands.push(BackupPackage {
                            i_user,
                            index: i,
                            commands: p_commands,
                        });
                    }
                }
            }
            if skipped_packages > 0 {
                info!(
                    "Restore completed with {skipped_packages} packages skipped (not found on device)"
                );
            }
            if !commands.is_empty() {
                commands.push(BackupPackage {
                    i_user: 0,
                    index: 0,
                    commands: vec![],
                });
            }
            Ok(RestoreResult {
                packages: commands,
                skipped_count: skipped_packages,
            })
        }
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::BackupSettings,
        uad_lists::{PackageState, Removal, UadList},
    };
    use tempfile::tempdir;

    fn package(name: &str, state: PackageState) -> CorePackage {
        CorePackage {
            name: name.to_string(),
            description: String::new(),
            state,
            removal: Removal::Recommended,
            list: UadList::Misc,
        }
    }

    #[test]
    fn restore_uses_device_indexes_and_skips_missing_packages() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("backup.json");
        let user = User::default();
        let backup = PhoneBackup {
            device_id: "test-device".to_string(),
            users: vec![UserBackup {
                id: user.id,
                packages: vec![
                    package("com.example.missing", PackageState::Disabled),
                    package("com.example.second", PackageState::Disabled),
                    package("com.example.first", PackageState::Disabled),
                ],
            }],
        };
        fs::write(&path, serde_json::to_vec(&backup).unwrap()).unwrap();
        let phone = Phone {
            android_sdk: 35,
            user_list: vec![user],
            ..Phone::default()
        };
        let settings = DeviceSettings {
            backup: BackupSettings {
                selected: Some(DisplayablePath { path }),
                selected_user: Some(user),
                ..BackupSettings::default()
            },
            ..DeviceSettings::default()
        };
        let packages = vec![vec![
            package("com.example.first", PackageState::Enabled),
            package("com.example.second", PackageState::Enabled),
        ]];
        let result = restore_backup(&phone, &packages, &settings).unwrap();
        let actions: Vec<_> = result
            .packages
            .iter()
            .filter(|p| !p.commands.is_empty())
            .collect();
        assert_eq!(result.skipped_count, 1);
        assert_eq!(actions.len(), 2);
        assert_eq!(actions[0].index, 1);
        assert!(actions[0].commands[0].ends_with("com.example.second"));
        assert_eq!(actions[1].index, 0);
        assert!(actions[1].commands[0].ends_with("com.example.first"));
        assert!(restore_backup(&phone, &[], &settings).is_err());
    }

    #[test]
    fn malformed_backup_and_missing_selection_return_errors() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("backup.json");
        fs::write(&path, "not JSON").unwrap();
        let backup = DisplayablePath { path };
        assert_eq!(
            list_available_backup_user(backup.clone()),
            Vec::<User>::new()
        );
        let settings = DeviceSettings {
            backup: BackupSettings {
                selected: Some(backup),
                ..BackupSettings::default()
            },
            ..DeviceSettings::default()
        };
        assert!(restore_backup(&Phone::default(), &[], &settings).is_err());
        assert!(restore_backup(&Phone::default(), &[], &DeviceSettings::default()).is_err());
    }
    #[test]
    fn backup_is_saved_in_the_device_folder() {
        let dir = tempdir().unwrap();
        let serial = "192.168.1.5:5555";
        let users = vec![User::default()];
        let packages = vec![vec![package("com.example.app", PackageState::Enabled)]];

        assert!(backup_phone(dir.path(), users.clone(), serial.to_string(), &[]).is_err());
        assert!(backup_phone(dir.path(), vec![], serial.to_string(), &packages).is_err());
        // The packages of the user could not be read.
        assert!(backup_phone(dir.path(), users.clone(), serial.to_string(), &[vec![]]).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

        let written = backup_phone(dir.path(), users, serial.to_string(), &packages).unwrap();
        let backups = list_available_backups(&device_backup_dir(dir.path(), serial));
        assert_eq!(backups.len(), 1);
        assert_eq!(backups[0].path, written);
        let saved: PhoneBackup =
            serde_json::from_slice(&fs::read(&backups[0].path).unwrap()).unwrap();
        assert_eq!(saved.device_id, serial);
        assert_eq!(saved.users[0].packages, packages[0]);
    }

    #[test]
    fn each_backup_keeps_its_own_snapshot() {
        let dir = tempdir().unwrap();
        let mut snapshots = Vec::new();
        for state in [
            PackageState::Enabled,
            PackageState::Disabled,
            PackageState::Uninstalled,
        ] {
            let path = backup_phone(
                dir.path(),
                vec![User::default()],
                "phone".into(),
                &[vec![package("com.example.app", state)]],
            )
            .unwrap();
            snapshots.push((path, state));
        }
        for (path, state) in snapshots {
            let saved: PhoneBackup = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(saved.users[0].packages[0].state, state);
        }
    }
}
