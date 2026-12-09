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

fn main() {
    let keys = ["PEEPOCHAT_TWITCH_CLIENT_ID", "VITE_TWITCH_CLIENT_ID"];
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let workspace_env = Path::new(&manifest_dir).join("../../.env");
    println!("cargo:rerun-if-env-changed=PEEPOCHAT_TWITCH_CLIENT_ID");
    println!("cargo:rerun-if-changed={}", workspace_env.display());
    let client_id = std::env::var("PEEPOCHAT_TWITCH_CLIENT_ID")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| read_env_file(&workspace_env, &keys))
        .unwrap_or_default();
    println!("cargo:rustc-env=PEEPOCHAT_BUILD_TWITCH_CLIENT_ID={client_id}");
}
