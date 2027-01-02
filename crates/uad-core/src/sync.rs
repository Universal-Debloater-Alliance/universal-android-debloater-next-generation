use crate::{
    adb::{ACommand as AdbCommand, PM_CLEAR_PACK, PackageId},
    uad_lists::PackageState,
};
use log::{error, info};
use retry::{OperationResult, delay::Fixed, retry};
use serde::{Deserialize, Serialize};

/// An Android device, typically a phone
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phone {
    /// Non-market name
    pub model: String, // could be `Copy`
    /// Android API level version
    pub android_sdk: u8,
    /// In theory, `len < u16::MAX` _should_ always be `true`.
    /// In practice, `len <= u8::MAX`.
    pub user_list: Vec<User>,
    /// Unique serial identifier
    pub adb_id: String, // could be `Copy`
}

impl Default for Phone {
    fn default() -> Self {
        Self {
            model: "fetching devices...".to_string(),
            android_sdk: 0,
            user_list: vec![],
            adb_id: String::default(),
        }
    }
}

impl std::fmt::Display for Phone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.model)
    }
}

/// `UserInfo` but relevant to UAD
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct User {
    pub id: u16,
    pub index: usize,
    pub protected: bool,
}

impl std::fmt::Display for User {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "user {}", self.id)
    }
}

/// An enum to contain different variants for errors yielded by ADB.
#[derive(Debug, Clone)]
pub enum AdbError {
    Generic(String),
}

/// Run an arbitrary shell action via the typed ADB wrapper.
/// This replaces the deprecated `adb_shell_command`.
///
/// If `serial` is empty, it lets ADB choose the default device.
pub fn run_adb_shell_action<S: AsRef<str>>(
    device_serial: S,
    action: &str,
) -> Result<String, AdbError> {
    let serial = device_serial.as_ref();

    match AdbCommand::new().shell(serial).raw(action) {
        Ok(o) => {
            if ["Error", "Failure"].iter().any(|&e| o.contains(e)) {
                let friendly_msg = make_friendly_error_message(&o, action);
                return Err(AdbError::Generic(friendly_msg));
            }
            info!("{action} -> {o}");
            Ok(o)
        }
        Err(err) => {
            if !err.contains("[not installed for") {
                let friendly_msg = make_friendly_error_message(&err, action);
                return Err(AdbError::Generic(friendly_msg));
            }
            Err(AdbError::Generic(err))
        }
    }
}

/// Convert common OEM-specific ADB error messages into user-friendly explanations.
fn make_friendly_error_message(error_output: &str, action: &str) -> String {
    // Common Samsung errors
    if error_output.contains("DELETE_FAILED_USER_RESTRICTED") {
        return format!(
            "Cannot uninstall: This package is restricted by the device manufacturer (Samsung Knox or similar).\n\
            Error: {error_output}\n\
            Tip: Try disabling the package instead, or check device settings for Knox/security restrictions."
        );
    }

    if error_output.contains("NOT_INSTALLED_FOR_USER") {
        return format!(
            "Package is not installed for the current user.\n\
            Error: {error_output}\n\
            Tip: The package may be installed for a different user profile or work profile."
        );
    }

    // Empty package name error
    if error_output.contains("Shell cannot change component state for null") {
        return format!(
            "Invalid package: Empty package name detected.\n\
            Error: {error_output}\n\
            Tip: Please refresh the package list and try again."
        );
    }

    // Generic permission errors
    if error_output.contains("Permission denied")
        || error_output.contains("INSTALL_FAILED_PERMISSION_MODEL_DOWNGRADE")
    {
        return format!(
            "Permission denied: Insufficient privileges to perform this action.\n\
            Error: {error_output}\n\
            Tip: This may require root access or the package is protected by the system."
        );
    }

    // Work profile / managed device errors
    if error_output.contains("DELETE_FAILED_DEVICE_POLICY_MANAGER") {
        return format!(
            "Cannot modify: Package is managed by device policy (MDM/EMM).\n\
            Error: {error_output}\n\
            Tip: Contact your IT administrator if this is a work device."
        );
    }

    // Generic failure with context
    format!("{action} -> {error_output}")
}

/// If `None`, returns an empty String, not " --user 0"
#[must_use]
pub fn user_flag(user_id: Option<User>) -> String {
    user_id.map_or_else(String::new, |user| format!(" --user {}", user.id))
}

// Minimum information for processing adb commands
#[derive(Debug, Deserialize, Serialize, Clone, PartialEq, Eq)]
pub struct CorePackage {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub removal: crate::uad_lists::Removal,
    #[serde(default)]
    pub state: PackageState,
    #[serde(default)]
    pub list: crate::uad_lists::UadList,
}

#[must_use]
pub fn apply_pkg_state_commands(
    package: &CorePackage,
    wanted_state: PackageState,
    selected_user: User,
    phone: &Phone,
) -> Vec<String> {
    // https://github.com/Universal-Debloater-Alliance/universal-android-debloater/wiki/ADB-reference
    // ALWAYS PUT THE COMMAND THAT CHANGES THE PACKAGE STATE FIRST!
    let commands = match wanted_state {
        PackageState::Enabled => match package.state {
            PackageState::Disabled => vec!["pm enable"],
            PackageState::Uninstalled => match phone.android_sdk {
                i if i >= 23 => vec!["cmd package install-existing"],
                21 | 22 => vec!["pm unhide"],
                19 | 20 => vec!["pm unblock", PM_CLEAR_PACK],
                _ => unreachable!("already prevented by the GUI"),
            },
            _ => vec![],
        },
        PackageState::Disabled => match package.state {
            PackageState::Uninstalled | PackageState::Enabled => {
                if supports_disabling(phone) {
                    vec!["pm disable-user", "am force-stop", PM_CLEAR_PACK]
                } else {
                    vec![]
                }
            }
            _ => vec![],
        },
        PackageState::Uninstalled => match package.state {
            PackageState::Enabled | PackageState::Disabled => match phone.android_sdk {
                sdk if sdk >= 23 => vec!["pm uninstall"], // > Marshmallow (6.0)
                21 | 22 => vec!["pm hide", PM_CLEAR_PACK], // Lollipop (5.x)
                _ => vec!["pm block", PM_CLEAR_PACK], // Disable mode is unavailable on older devices because the specific ADB commands need root
            },
            _ => vec![],
        },
        PackageState::All => vec![],
    }; // this should be a `tinyvec`, as `len <= 4`

    let user = supports_multi_user(phone).then_some(selected_user);
    request_builder(&commands, &package.name, user)
}

/// Build a command request to be sent via ADB to a device.
/// `commands` accepts one or more ADB shell commands
/// which act on a common `package` and `user`.
#[must_use]
pub fn request_builder(commands: &[&str], package: &str, user: Option<User>) -> Vec<String> {
    // Defense-in-depth: `package` is interpolated verbatim into a device-shell
    // action, so refuse any invalid name/ID. Every current caller already
    // reconciles the name against the live device package list before reaching
    // here, so this rejects nothing legitimate — it just keeps the no-injection
    // guarantee local to the sink instead of relying on each caller to sanitise.
    // Fail closed: emit no command for a malformed name rather than an injectable
    // device-shell string.
    if PackageId::new(package).is_none() {
        error!("request_builder: refusing invalid package name: {package:?}");
        return Vec::new();
    }
    let maybe_user_flag = user_flag(user);
    commands
        .iter()
        .map(|c| format!("{c}{maybe_user_flag} {package}"))
        .collect()
}

/// Get the model by querying the `ro.product.model` property.
///
/// If `serial` is empty, it lets ADB choose the default device.
#[must_use]
pub fn get_device_model(serial: &str) -> String {
    AdbCommand::new()
        .shell(serial)
        .getprop("ro.product.model")
        .unwrap_or_else(|err| {
            eprintln!("ERROR: {err}");
            error!("{err}");
            if err.contains("adb: no devices/emulators found") {
                "no devices/emulators found".to_string()
            } else {
                err
            }
        })
}

/// Get the brand by querying the `ro.product.brand` property.
///
/// If `serial` is empty, it lets ADB choose the default device.
#[must_use]
pub fn get_device_brand(serial: &str) -> String {
    AdbCommand::new()
        .shell(serial)
        .getprop("ro.product.brand")
        // `trim` is just-in-case
        .map_or_else(|_| String::new(), |s| s.trim().to_string())
}

/// Get Android SDK version by querying the
// `ro.build.version.sdk` property or defaulting to 0.
///
/// If `device_serial` is empty, it lets ADB choose the default device.
#[must_use]
pub fn get_android_sdk(device_serial: &str) -> u8 {
    AdbCommand::new()
        .shell(device_serial)
        .getprop("ro.build.version.sdk")
        .map_or(0, |sdk| {
            sdk.parse().expect("SDK version numeral must be valid")
        })
}

/// Capture the verified state of a package across all non-protected users.
/// This is used to detect cross-user behavior by comparing before and after states.
///
/// `Some(state)` means the package was found in that state; `None` means ADB
/// succeeded and confirmed the package does not exist for that user. Users
/// whose ADB query failed are omitted so failures never trigger false warnings.
#[must_use]
pub fn capture_cross_user_states(
    package_name: &str,
    device_serial: &str,
    target_user_id: u16,
    phone: &Phone,
) -> Vec<(u16, Option<PackageState>)> {
    phone
        .user_list
        .iter()
        .filter(|u| !u.protected && u.id != target_user_id)
        .filter_map(|u| {
            try_get_package_state(device_serial, package_name, Some(u.id))
                .ok()
                .map(|state| (u.id, state))
        })
        .collect()
}

fn is_confirmed_absent_or_uninstalled(
    states: &[(u16, Option<PackageState>)],
    user_id: u16,
) -> bool {
    states.iter().any(|(uid, state)| {
        *uid == user_id && matches!(state, None | Some(PackageState::Uninstalled))
    })
}

fn is_installed_state(state: Option<PackageState>) -> bool {
    matches!(state, Some(PackageState::Enabled | PackageState::Disabled))
}

fn detect_cross_user_behavior_from_states(
    target_user_id: u16,
    wanted_state: PackageState,
    actual_state: PackageState,
    before_states: &[(u16, Option<PackageState>)],
    after_states: &[(u16, Option<PackageState>)],
) -> Option<String> {
    if actual_state != wanted_state || wanted_state == PackageState::All {
        return None;
    }

    let restored_users: Vec<_> = after_states
        .iter()
        .filter_map(|(uid, after)| {
            let state = (*after)?;
            if state == PackageState::Uninstalled {
                return None;
            }
            is_confirmed_absent_or_uninstalled(before_states, *uid).then_some((*uid, state))
        })
        .collect();

    let mut warnings = Vec::new();
    if wanted_state == PackageState::Uninstalled {
        let uninstalled_users: Vec<_> = before_states
            .iter()
            .filter(|(uid, before)| {
                is_installed_state(*before)
                    && is_confirmed_absent_or_uninstalled(after_states, *uid)
            })
            .map(|(uid, _)| *uid)
            .collect();
        if !uninstalled_users.is_empty() {
            let user_list = uninstalled_users
                .iter()
                .map(|uid| format!("user {uid}"))
                .collect::<Vec<_>>()
                .join(", ");
            warnings.push(format!(
                "Detected cross-user uninstall: package was also uninstalled from {user_list} after uninstalling from user {target_user_id}"
            ));
        }
    }

    if !restored_users.is_empty() {
        let user_list = restored_users
            .iter()
            .map(|(uid, state)| format!("user {uid} ({state:?})"))
            .collect::<Vec<_>>()
            .join(", ");
        let action = match wanted_state {
            PackageState::Uninstalled => "uninstalling",
            PackageState::Enabled => "enabling",
            PackageState::Disabled => "disabling",
            PackageState::All => return None,
        };
        warnings.push(format!(
            "Detected cross-user restoration: package exists on {user_list} after {action} from user {target_user_id}"
        ));
    }

    (!warnings.is_empty()).then(|| warnings.join("\n"))
}

/// Detect cross-user behavior and return appropriate notification message.
/// This handles unexpected cross-user behavior per user:
/// - Case A: Uninstall → Restore (package appears on a user that didn't have it)
/// - Case B: Uninstall → Uninstall (package disappears from a user that previously had it)
/// - Case C: Restore → Restore (package appears on a user that didn't have it)
///
/// Users whose before or after ADB query failed are omitted from the maps and
/// never trigger a false warning.
#[must_use]
pub fn detect_cross_user_behavior(
    package_name: &str,
    device_serial: &str,
    target_user_id: u16,
    wanted_state: PackageState,
    actual_state: PackageState,
    phone: &Phone,
    before_states: &[(u16, Option<PackageState>)],
) -> Option<String> {
    if actual_state != wanted_state || phone.user_list.len() < 2 {
        return None;
    }

    let after_states =
        capture_cross_user_states(package_name, device_serial, target_user_id, phone);
    detect_cross_user_behavior_from_states(
        target_user_id,
        wanted_state,
        actual_state,
        before_states,
        &after_states,
    )
}

#[must_use]
pub const fn supports_disabling(dev: &Phone) -> bool {
    // >= Marshmallow (6.0)
    dev.android_sdk >= 23
}

/// Check if it might support multi-user mode,
/// by simply comparing SDK version.
/// `true` isn't reliable, you can only trust `false`.
///
/// See:
/// - <https://source.android.com/docs/devices/admin/multi-user#applying_the_overlay>
/// - <https://developer.android.com/reference/android/os/UserManager#supportsMultipleUsers()>
#[must_use]
pub const fn supports_multi_user(dev: &Phone) -> bool {
    // >= Lollipop (5.0)
    dev.android_sdk >= 21
}

/// Check if a `user_id` is protected on a device by trying
/// to list associated packages.
///
/// If `device_serial` is empty, it lets ADB choose the default device.
pub fn is_protected_user<S: AsRef<str>>(user_id: u16, device_serial: S) -> bool {
    AdbCommand::new()
        .shell(device_serial)
        .pm()
        .list_packages_sys(None, Some(user_id))
        .is_err()
}

#[must_use]
pub fn list_users_idx_prot(device_serial: &str) -> Vec<User> {
    AdbCommand::new()
        .shell(device_serial)
        .pm()
        .list_users()
        .map_or_else(
            |_| Vec::new(),
            |out| {
                out.into_iter()
                    .enumerate()
                    .map(|(i, user)| {
                        let id = user.get_id();
                        User {
                            id,
                            index: i,
                            protected: is_protected_user(id, device_serial),
                        }
                    })
                    .collect()
            },
        )
}

/// This matches serials (`getprop ro.serialno`)
/// that are authorized by the user.
#[must_use]
pub fn get_devices_list() -> Vec<Phone> {
    retry(
        Fixed::from_millis(500).take(if cfg!(debug_assertions) { 3 } else { 10 }),
        || match AdbCommand::new().devices() {
            Ok(devices) => {
                let mut device_list: Vec<Phone> = vec![];
                if devices.iter().all(|(_, stat)| stat != "device") {
                    return OperationResult::Retry(vec![]);
                }
                for device in devices {
                    let serial = &device.0;
                    device_list.push(Phone {
                        model: format!("{} {}", get_device_brand(serial), get_device_model(serial)),
                        android_sdk: get_android_sdk(serial),
                        user_list: list_users_idx_prot(serial),
                        adb_id: serial.clone(),
                    });
                }
                OperationResult::Ok(device_list)
            }
            Err(err) => {
                error!("get_devices_list() -> {err}");
                let test: Vec<Phone> = vec![];
                OperationResult::Retry(test)
            }
        },
    )
    .unwrap_or_default()
}

#[must_use]
pub fn initial_load() -> bool {
    match AdbCommand::new().devices() {
        Ok(_devices) => true,
        Err(_err) => false,
    }
}

/// Query the current state of a package on a device, distinguishing confirmed
/// absence (`Ok(None)`) from failed ADB queries (`Err`).
pub fn try_get_package_state(
    device_serial: &str,
    package_name: &str,
    user_id: Option<u16>,
) -> Result<Option<PackageState>, String> {
    use crate::adb::{ACommand as AdbCommand, PmListPacksFlag};

    let mut first_err: Option<String> = None;
    for (flag, state) in [
        (PmListPacksFlag::OnlyEnabled, PackageState::Enabled),
        (PmListPacksFlag::OnlyDisabled, PackageState::Disabled),
        (
            PmListPacksFlag::IncludeUninstalled,
            PackageState::Uninstalled,
        ),
    ] {
        match AdbCommand::new()
            .shell(device_serial)
            .pm()
            .list_packages_sys(Some(flag), user_id)
        {
            Ok(packages) => {
                if packages.contains(&package_name.to_string()) {
                    // IncludeUninstalled also lists enabled/disabled packages, so
                    // treat a match as Uninstalled only if earlier queries succeeded.
                    if state == PackageState::Uninstalled
                        && let Some(err) = first_err
                    {
                        return Err(err);
                    }
                    return Ok(Some(state));
                }
            }
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
    }

    first_err.map_or(Ok(None), Err)
}

/// Get the current state of a package on a device
#[must_use]
pub fn get_package_state(
    device_serial: &str,
    package_name: &str,
    user_id: Option<u16>,
) -> Option<PackageState> {
    try_get_package_state(device_serial, package_name, user_id)
        .ok()
        .flatten()
}

/// Verify the current state of a package on a device.
/// Returns the package state, or `None` if the package doesn't exist.
#[must_use]
pub fn verify_package_state(
    package_name: &str,
    device_serial: &str,
    user_id: Option<u16>,
) -> Option<PackageState> {
    get_package_state(device_serial, package_name, user_id)
}

/// Check if a package exists on any other users besides the target user.
/// This helps detect OEM-specific cross-user restoration behavior.
///
/// Only includes users where the package exists in a non-uninstalled state
/// (i.e., Enabled or Disabled).
#[must_use]
pub fn check_cross_user_package_existence(
    package_name: &str,
    device_serial: &str,
    target_user_id: u16,
    phone: &Phone,
) -> Vec<(u16, PackageState)> {
    let mut other_user_states = Vec::new();

    for user in &phone.user_list {
        if user.id != target_user_id
            && !user.protected
            && let Some(state) = verify_package_state(package_name, device_serial, Some(user.id))
            && state != PackageState::Uninstalled
        {
            other_user_states.push((user.id, state));
        }
    }

    other_user_states
}

/// Creates a `CorePackage` with the specified state, preserving other fields from the original.
fn package_with_state(package: &CorePackage, state: PackageState) -> CorePackage {
    CorePackage {
        state,
        ..package.clone()
    }
}

/// Executes the first available command and returns the result.
fn execute_first_command(commands: &[String], phone: &Phone) -> Result<(), String> {
    if commands.is_empty() {
        return Err("No command available".to_string());
    }
    AdbCommand::new()
        .shell(&phone.adb_id)
        .raw(&commands[0])
        .map(|_| ())
        .map_err(|err| err.clone())
}

/// Attempt fallback action when package state verification fails
pub fn attempt_fallback(
    package: &CorePackage,
    wanted_state: PackageState,
    actual_state: PackageState,
    user: User,
    phone: &Phone,
) -> Result<String, String> {
    match (wanted_state, actual_state) {
        // Case 1: Tried to uninstall but package was reinstalled -> disable it
        (PackageState::Uninstalled, PackageState::Enabled) => {
            let pkg = package_with_state(package, PackageState::Enabled);
            let commands = apply_pkg_state_commands(&pkg, PackageState::Disabled, user, phone);
            execute_first_command(&commands, phone)
                .map(|()| "disabled package instead of uninstalling".to_string())
                .map_err(|e| format!("Failed to disable package: {e}"))
        }

        // Case 2: Tried to disable but package re-enabled itself -> try uninstall
        (PackageState::Disabled, PackageState::Enabled) => {
            let pkg = package_with_state(package, PackageState::Enabled);
            let commands = apply_pkg_state_commands(&pkg, PackageState::Uninstalled, user, phone);
            execute_first_command(&commands, phone)
                .map_err(|e| format!("Failed to uninstall: {e}"))?;

            // Verify the package was actually uninstalled
            match verify_package_state(&package.name, &phone.adb_id, Some(user.id)) {
                Some(PackageState::Uninstalled) | None => {
                    Ok("uninstalled package instead of disabling".to_string())
                }
                _ => Err("Package still exists after uninstall attempt".to_string()),
            }
        }

        // Case 3: Tried to enable but package was disabled -> try uninstall then reinstall
        (PackageState::Enabled, PackageState::Disabled) => {
            let pkg = package_with_state(package, PackageState::Disabled);
            let uninstall_cmds =
                apply_pkg_state_commands(&pkg, PackageState::Uninstalled, user, phone);
            execute_first_command(&uninstall_cmds, phone)
                .map_err(|e| format!("Failed to uninstall for reinstall: {e}"))?;

            // Now try to reinstall/enable
            let pkg_uninstalled = package_with_state(package, PackageState::Uninstalled);
            let enable_cmds =
                apply_pkg_state_commands(&pkg_uninstalled, PackageState::Enabled, user, phone);

            if enable_cmds.is_empty() {
                return Ok("uninstalled package but couldn't reinstall".to_string());
            }

            execute_first_command(&enable_cmds, phone)
                .map(|()| "uninstalled and reinstalled package to enable it".to_string())
                .map_err(|e| format!("Failed to reinstall package: {e}"))
        }

        // Other cases - no fallback available
        _ => Err(format!(
            "No fallback available for wanted state {wanted_state:?} and actual state {actual_state:?}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uninstall_detects_cross_user_removal_even_when_another_user_keeps_package() {
        let before = [
            (10, Some(PackageState::Enabled)),
            (11, Some(PackageState::Enabled)),
        ];
        let after = [
            (10, Some(PackageState::Uninstalled)),
            (11, Some(PackageState::Enabled)),
        ];
        let msg = detect_cross_user_behavior_from_states(
            0,
            PackageState::Uninstalled,
            PackageState::Uninstalled,
            &before,
            &after,
        )
        .unwrap();
        assert!(msg.contains("cross-user uninstall"), "{msg}");
        assert!(msg.contains("user 10"), "{msg}");
        assert!(!msg.contains("user 11"), "{msg}");
        assert!(!msg.contains("restoration"), "{msg}");
    }

    #[test]
    fn failed_queries_never_trigger_false_cross_user_warnings() {
        // Missing before entry means the pre-action ADB query failed.
        let restored_after = [(10, Some(PackageState::Enabled))];
        assert_eq!(
            detect_cross_user_behavior_from_states(
                0,
                PackageState::Enabled,
                PackageState::Enabled,
                &[],
                &restored_after,
            ),
            None
        );

        // Missing after entry means the post-action ADB query failed.
        let installed_before = [(10, Some(PackageState::Enabled))];
        assert_eq!(
            detect_cross_user_behavior_from_states(
                0,
                PackageState::Uninstalled,
                PackageState::Uninstalled,
                &installed_before,
                &[],
            ),
            None
        );
    }

    #[test]
    fn confirmed_absent_before_still_reports_cross_user_restoration() {
        let before = [(10, None), (11, Some(PackageState::Uninstalled))];
        let after = [
            (10, Some(PackageState::Enabled)),
            (11, Some(PackageState::Disabled)),
        ];
        let msg = detect_cross_user_behavior_from_states(
            0,
            PackageState::Enabled,
            PackageState::Enabled,
            &before,
            &after,
        )
        .unwrap();
        assert!(msg.contains("cross-user restoration"), "{msg}");
        assert!(msg.contains("user 10 (Enabled)"), "{msg}");
        assert!(msg.contains("user 11 (Disabled)"), "{msg}");
    }

    #[test]
    fn uninstall_reports_both_removal_and_restoration_when_both_occur() {
        let before = [(10, Some(PackageState::Enabled)), (11, None)];
        let after = [(10, None), (11, Some(PackageState::Enabled))];
        let msg = detect_cross_user_behavior_from_states(
            0,
            PackageState::Uninstalled,
            PackageState::Uninstalled,
            &before,
            &after,
        )
        .unwrap();
        assert!(msg.contains("cross-user uninstall"), "{msg}");
        assert!(msg.contains("user 10"), "{msg}");
        assert!(msg.contains("cross-user restoration"), "{msg}");
        assert!(msg.contains("user 11 (Enabled)"), "{msg}");
    }
}
