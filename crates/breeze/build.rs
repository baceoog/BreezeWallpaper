use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=Breeze.ico");
    println!("cargo:rerun-if-changed=icon.rc");
    if env::var_os("CARGO_FEATURE_DESKTOP").is_none() {
        return;
    }
    let res = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("icon.res");
    let status = Command::new("rc.exe")
        .args(["/nologo", "/fo"])
        .arg(&res)
        .arg("icon.rc")
        .status()
        .expect("Windows SDK rc.exe");
    assert!(status.success(), "icon.rc compilation failed");
    println!("cargo:rustc-link-arg-bin=Breeze={}", res.display());
}
