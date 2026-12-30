use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=../src/locale");
    println!("cargo:rerun-if-changed=../src/tutorial");
    println!("cargo:rerun-if-changed=../src/markdownLanguages.ts");
    println!("cargo:rerun-if-changed=locales.mjs");
    println!("cargo:rerun-if-changed=native.json");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("messages.json");
    let status = Command::new("node")
        .args(["locales.mjs"])
        .arg(output)
        .status()
        .expect("Node.js 24 is required to read the shared localization tables");
    assert!(
        status.success(),
        "failed to build native localization tables"
    );
}
