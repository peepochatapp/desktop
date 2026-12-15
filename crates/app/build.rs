use std::fs;
use std::path::Path;

fn read_env_file(path: &Path, keys: &[&str]) -> Option<String> {
    let contents = fs::read_to_string(path).ok()?;
    contents.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        if !keys.contains(&key.trim()) {
            return None;
        }
        let value = value.trim().trim_matches('"').trim_matches('\'');
        (!value.is_empty()).then(|| value.to_string())
    })
}

fn embed_windows_resources(manifest_dir: &Path) {
    let nightly = env!("CARGO_PKG_VERSION_PRE").starts_with("nightly.");
    println!("cargo:rustc-check-cfg=cfg(nightly_build)");
    let icon = if nightly {
        println!("cargo:rustc-cfg=nightly_build");
        manifest_dir.join("packaging/icons/nightly/icon.ico")
    } else {
        manifest_dir.join("packaging/icons/icon.ico")
    };
    println!("cargo:rerun-if-changed={}", icon.display());
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon(&icon.to_string_lossy())
        .set("ProductName", "Peepochat")
        .set("FileDescription", "Peepochat")
        .set("CompanyName", "rcw.lol")
        .set("LegalCopyright", "Copyright © 2026 Riley Wilson")
        .set("InternalName", "peepochat")
        .set("OriginalFilename", "peepochat.exe");
    if let Err(error) = resource.compile() {
        panic!("failed to embed Windows resources: {error}");
    }
}

fn main() {
    let keys = ["PEEPOCHAT_TWITCH_CLIENT_ID", "VITE_TWITCH_CLIENT_ID"];
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let manifest_dir = Path::new(&manifest_dir);
    embed_windows_resources(manifest_dir);
    let workspace_env = manifest_dir.join("../../.env");
    println!("cargo:rerun-if-env-changed=PEEPOCHAT_TWITCH_CLIENT_ID");
    println!("cargo:rerun-if-changed={}", workspace_env.display());
    let client_id = std::env::var("PEEPOCHAT_TWITCH_CLIENT_ID")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| read_env_file(&workspace_env, &keys))
        .unwrap_or_default();
    println!("cargo:rustc-env=PEEPOCHAT_BUILD_TWITCH_CLIENT_ID={client_id}");
}
