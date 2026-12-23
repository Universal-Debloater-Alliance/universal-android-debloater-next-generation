use std::{env, path::Path};

fn main() {
    println!("cargo::rustc-check-cfg=cfg(android_helper)");
    println!("cargo::rerun-if-env-changed=UAD_ANDROID_HELPER");
    let path = match env::var("UAD_ANDROID_HELPER") {
        Ok(path) => path,
        Err(env::VarError::NotPresent) => return,
        Err(env::VarError::NotUnicode(_)) => panic!("UAD_ANDROID_HELPER must be UTF-8"),
    };
    assert!(
        Path::new(&path).is_absolute() && Path::new(&path).is_file(),
        "UAD_ANDROID_HELPER must be the absolute path of a file: {path}"
    );
    println!("cargo::rerun-if-changed={path}");
    println!("cargo::rustc-cfg=android_helper");
}
