#![cfg(windows)]

//! A cache with `known-pipelines.bin` but no `known-shaders.bin` (issue #12:
//! "only known-pipelines.bin copied in"). The workers cannot open the shaders
//! the pipelines name; the warm used to drop every pipeline uncounted ("0 made
//! (0 have no host pipeline, 0 ended their process)") after two process starts
//! each, and never write `warm-done.txt`.

use std::fs;
use std::process::Command;

#[test]
fn warm_without_known_shaders_says_so() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let pipelines = cache.join("pipelines");
    fs::create_dir_all(&pipelines).unwrap();
    let mut book = Vec::new();
    for id in [0x11u8, 0x22, 0x33] {
        book.extend(16u32.to_le_bytes());
        book.extend([id; 16]);
    }
    fs::write(pipelines.join("known-pipelines.bin"), book).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_victory"))
        .current_dir(root.path())
        .env_remove("VICTORY_CONFIG")
        .env_remove("VICTORY_WARM_BAD")
        .env("VICTORY_CACHE_DIR", &cache)
        .env("VICTORY_DATA_DIR", root.path().join("data"))
        .env_remove("VICTORY_D3D12_ADAPTER")
        .env("VICTORY_D3D12_WARP", "0")
        .args(["warm", "--jobs", "1"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "warm went on without known-shaders.bin:\n{stdout}\n{stderr}");
    assert!(stderr.contains("known-shaders.bin"), "{stdout}\n{stderr}");
    assert!(!pipelines.join("warm-bad.txt").exists() || fs::read_to_string(pipelines.join("warm-bad.txt")).unwrap().trim().is_empty());
}
