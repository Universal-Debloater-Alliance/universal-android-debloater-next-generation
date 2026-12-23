//! App names and icons, read by a small helper that runs on the phone.
//! See `android/UadHelper.kt`.

use crate::adb::{ACommand as AdbCommand, PackageId};
use base64::{Engine, prelude::BASE64_STANDARD};
use std::{collections::HashMap, io::Write};

#[cfg(android_helper)]
const HELPER: Option<&[u8]> = Some(include_bytes!(env!("UAD_ANDROID_HELPER")));
#[cfg(not(android_helper))]
const HELPER: Option<&[u8]> = None;

const MAX_NAME_CHARS: usize = 100;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppInfo {
    pub name: Option<String>,
    /// PNG
    pub icon: Option<Vec<u8>>,
}

/// Package name -> app info
pub type AppInfoMap = HashMap<String, AppInfo>;

/// `icon_size` is in pixels. Without it, icons aren't read.
///
/// Returns an empty map if UAD-ng was built without the helper.
pub fn fetch_app_info(device_serial: &str, icon_size: Option<u32>) -> Result<AppInfoMap, String> {
    let Some(helper) = HELPER else {
        return Ok(AppInfoMap::new());
    };
    let local = tempfile::NamedTempFile::with_prefix("uad-ng-")
        .and_then(|mut file| file.write_all(helper).map(|()| file.into_temp_path()))
        .map_err(|e| format!("Could not save the helper: {e}"))?;
    // Reuse the random name, so other runs don't delete this one's files.
    let name = local.file_name().ok_or("The helper has no file name")?;
    let dir = format!("/data/local/tmp/{}", name.display());

    let size = icon_size.map_or_else(String::new, |size| size.to_string());
    let output = AdbCommand::new()
        .push(device_serial, &local, &format!("{dir}/helper.dex"))
        .and_then(|_| {
            AdbCommand::new().shell(device_serial).raw(&format!(
                "CLASSPATH={dir}/helper.dex app_process / UadHelper {size} 2>&1; rm -rf {dir}"
            ))
        })
        .unwrap_or_else(|error| error);
    parse_app_info(&output).ok_or_else(|| {
        let output: String = output.chars().take(200).collect();
        format!("Unexpected helper output: {output:?}")
    })
}

/// Returns `None` if the output is incomplete.
fn parse_app_info(output: &str) -> Option<AppInfoMap> {
    let mut apps = AppInfoMap::new();
    for line in output.lines() {
        // Old Android versions can end lines with several `\r`.
        let line = line.trim_end_matches('\r');
        if line == "done" {
            return Some(apps);
        }
        let mut fields = line.split('\t');
        if let (Some(package), Some(name), Some(icon)) =
            (fields.next(), fields.next(), fields.next())
            && PackageId::new(package).is_some()
        {
            let name = clean_name(name);
            let icon = BASE64_STANDARD.decode(icon).unwrap_or_default();
            let app = AppInfo {
                name: (!name.is_empty()).then_some(name),
                icon: (!icon.is_empty()).then_some(icon),
            };
            apps.insert(package.to_owned(), app);
        }
    }
    None
}

/// Removes characters that could mess up the terminal or disguise the name.
fn clean_name(name: &str) -> String {
    name.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
        .take(MAX_NAME_CHARS)
        .collect::<String>()
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adb::to_trimmed_utf8;

    #[test]
    fn parses_names_and_icons() {
        let app = |name: Option<&str>, icon: Option<&[u8]>| AppInfo {
            name: name.map(str::to_owned),
            icon: icon.map(<[u8]>::to_vec),
        };
        let output = "WARNING: linker: some\tnotice\t\r\n\
            com.example.both\tCamera\taWNvbg==\r\r\n\
            com.example.name\tCamera\t\n\
            com.example.icon\t\taWNvbg==\n\
            com.example.badicon\tCamera\t!!\n\
            com.example.none\t\t\ndone";
        assert_eq!(
            parse_app_info(&to_trimmed_utf8(output.as_bytes())),
            Some(AppInfoMap::from([
                (
                    "com.example.both".into(),
                    app(Some("Camera"), Some(b"icon"))
                ),
                ("com.example.name".into(), app(Some("Camera"), None)),
                ("com.example.icon".into(), app(None, Some(b"icon"))),
                ("com.example.badicon".into(), app(Some("Camera"), None)),
                ("com.example.none".into(), app(None, None)),
            ]))
        );
        assert_eq!(parse_app_info("com.example.name\tCamera\t\nAborted"), None);
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name(" \u{1b}[31mGmail\u{202e}\u{7} "), "[31mGmail");
        assert_eq!(clean_name(&"a".repeat(500)).len(), MAX_NAME_CHARS);
    }
}
