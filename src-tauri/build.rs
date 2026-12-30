fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").expect("Cargo target OS is required");
    assert!(
        matches!(target_os.as_str(), "windows" | "macos"),
        "OC2ModHub only supports Windows and macOS (target OS: {target_os})"
    );
    embed_download_defaults();
    embed_repository_sources();
    embed_publish_config();
    embed_gitcode_oauth();
    link_windows_test_manifest();
    // GPUI already embeds a per-monitor DPI manifest with Common Controls v6.
    // Keep Tauri's version and icon resources, but only one RT_MANIFEST.
    let windows = tauri_build::WindowsAttributes::new_without_app_manifest();
    tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows))
        .expect("build desktop resources")
}

fn embed_download_defaults() {
    let source = "../src/downloadDefaults.json";
    println!("cargo:rerun-if-changed={source}");
    let json = std::fs::read_to_string(source).expect("read shared download defaults");
    let values: serde_json::Value =
        serde_json::from_str(&json).expect("parse shared download defaults");
    let mut generated = String::new();
    for key in [
        "timeout_min_seconds",
        "timeout_max_seconds",
        "api_timeout_seconds",
        "first_byte_timeout_seconds",
    ] {
        use std::fmt::Write as _;
        let value = values[key]
            .as_u64()
            .unwrap_or_else(|| panic!("invalid download default: {key}"));
        writeln!(
            generated,
            "const {}: u64 = {value};",
            key.to_ascii_uppercase()
        )
        .unwrap();
    }
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(output.join("download_defaults.rs"), generated)
        .expect("write shared download defaults");
}

fn embed_gitcode_oauth() {
    let mut generated = String::new();
    for name in ["CLIENT_ID", "CLIENT_SECRET", "SCOPE"] {
        let variable = format!("OC2_GITCODE_OAUTH_{name}");
        println!("cargo:rerun-if-env-changed={variable}");
        // Scope is optional: an empty value omits the authorize parameter,
        // leaving the granted permissions to the provider/application defaults.
        let value = std::env::var(variable).unwrap_or_default();
        generated.push_str(&format!(
            "pub const GITCODE_OAUTH_{name}: &str = {:?};\n",
            value.trim()
        ));
    }
    let output =
        std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("gitcode_oauth.rs");
    std::fs::write(output, generated).expect("无法写入 GitCode OAuth 配置");
}

/// 发布应用配置从构建环境读取；仅 GitHub Secret 保留本机忽略文件后备。
/// 缺失时注入空串，由发布授权入口统一检查，不回退到另一套应用身份。
fn embed_publish_config() {
    let manifest = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let local = manifest
        .join("..")
        .join(".tmp")
        .join("github-app-secret.txt");
    println!("cargo:rerun-if-env-changed=OC2_GITHUB_APP_CLIENT_SECRET");
    println!("cargo:rerun-if-env-changed=OC2_GITHUB_APP_CLIENT_ID");
    println!("cargo:rerun-if-changed={}", local.display());
    let client_id = std::env::var("OC2_GITHUB_APP_CLIENT_ID")
        .unwrap_or_default()
        .trim()
        .to_string();
    let secret = std::env::var("OC2_GITHUB_APP_CLIENT_SECRET")
        .ok()
        .or_else(|| std::fs::read_to_string(&local).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_default();
    let output =
        std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("github_app.rs");
    let mut generated = format!(
        "pub const GITHUB_APP_CLIENT_ID: &str = {client_id:?};\npub const GITHUB_APP_CLIENT_SECRET: &str = {secret:?};\n"
    );
    for (variable, constant) in [
        ("OC2_GITHUB_APP_INSTALL_URL", "PUBLISH_INSTALL_URL"),
        ("OC2_PUBLISH_CALLBACK_URL", "CALLBACK_URL"),
    ] {
        println!("cargo:rerun-if-env-changed={variable}");
        let value = std::env::var(variable).unwrap_or_default();
        generated.push_str(&format!(
            "pub const {constant}: &str = {:?};\n",
            value.trim()
        ));
    }
    std::fs::write(output, generated).expect("无法写入 GitHub App 凭据");
}

fn link_windows_test_manifest() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }
    // Tauri embeds Common Controls v6 only into app binaries, not test executables.
    let manifest = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("tests/windows-webview.manifest");
    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rustc-link-arg-tests=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-tests=/MANIFESTINPUT:{}",
        manifest.display()
    );
}

fn embed_repository_sources() {
    let root =
        std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("resources");
    let mut pending = vec![root.clone()];
    let mut files = Vec::new();
    while let Some(directory) = pending.pop() {
        println!("cargo:rerun-if-changed={}", directory.display());
        for entry in std::fs::read_dir(directory).expect("无法读取内置仓库源目录") {
            let entry = entry.expect("无法读取内置仓库源文件");
            let file_type = entry.file_type().expect("无法读取内置仓库源文件类型");
            let path = entry.path();
            if file_type.is_dir() {
                pending.push(path);
            } else if file_type.is_file()
                && path
                    .extension()
                    .is_some_and(|extension| extension == "toml")
            {
                files.push(path);
            }
        }
    }
    files.sort();
    let mut generated = String::from("const BUNDLED_SOURCES: &[(&str, &str)] = &[\n");
    for path in files {
        println!("cargo:rerun-if-changed={}", path.display());
        let relative = path
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        generated.push_str(&format!(
            "    ({relative:?}, include_str!({:?})),\n",
            path.to_string_lossy()
        ));
    }
    generated.push_str("];\n");
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap())
        .join("repository_sources.rs");
    std::fs::write(output, generated).expect("无法打包内置仓库源");
}
