use std::{env, fs, process::Command};
use uad_core::{config::Config, init_portable_storage, save::backup_phone, sync::User, utils};

#[test]
fn portable_files_follow_the_executable() {
    // Run in a disposable directory so the test cannot overwrite real app data.
    if env::var_os("UAD_PORTABLE_TEST_CHILD").is_none() {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("portable app");
        fs::create_dir(&app).unwrap();
        let exe = app.join("test.exe");
        fs::copy(env::current_exe().unwrap(), &exe).unwrap();
        let mut child = Command::new(exe);
        // Keep the coverage profile in the parent's directory when changing cwd.
        if let Some(profile) = env::var_os("LLVM_PROFILE_FILE") {
            child.env("LLVM_PROFILE_FILE", std::path::absolute(profile).unwrap());
        }
        let status = child
            .current_dir(temp.path())
            .env("UAD_PORTABLE_TEST_CHILD", "1")
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
        return;
    }

    init_portable_storage().unwrap();
    let data = env::current_dir().unwrap().join("portable app/uad");
    let config = data.join("config.toml");
    let initial = Config::load_configuration_file();
    assert!(
        !fs::read_to_string(&config)
            .unwrap()
            .contains("backup_folder")
    );
    fs::write(
        config,
        "[general]\ntheme='Light'\nexpert_mode=false\nbackup_folder='old-location'\n",
    )
    .unwrap();
    assert_eq!(Config::load_configuration_file().general.theme, "Light");
    backup_phone(vec![], "sample".into(), &[]).unwrap();
    // macOS can report the same temporary directory under /var and /private/var.
    assert_eq!(
        initial.general.backup_folder.canonicalize().unwrap(),
        data.join("backups").canonicalize().unwrap()
    );
    assert_eq!(
        fs::read_dir(data.join("backups/sample")).unwrap().count(),
        1
    );
    utils::export_selection(&["sample.package".into()]).unwrap();
    assert_eq!(
        fs::read_to_string(data.join("selection_export.txt")).unwrap(),
        "sample.package"
    );
    utils::export_packages(User::default(), &[vec![]]).unwrap();
    assert!(fs::read_dir(data).unwrap().any(|entry| {
        entry
            .unwrap()
            .path()
            .extension()
            .is_some_and(|ext| ext == "csv")
    }));
}
