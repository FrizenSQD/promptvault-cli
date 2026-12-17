use std::fs;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use promptvault_cli::storage::Vault;

#[test]
fn concurrent_add_processes_preserve_all_entries() {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("pv-concurrent-{}-{}", std::process::id(), ts));
    fs::create_dir_all(&dir).unwrap();
    let vault_path = dir.join("vault.json");

    let bin = env!("CARGO_BIN_EXE_promptvault-cli");
    let count = 10;
    let mut children = Vec::with_capacity(count);

    for i in 0..count {
        let child = Command::new(bin)
            .arg("--vault")
            .arg(&vault_path)
            .arg("add")
            .arg(format!("concurrent-{}", i))
            .arg("--body")
            .arg(format!("Prompt body #{}", i))
            .spawn()
            .expect("failed to spawn promptvault-cli");
        children.push(child);
    }

    for (i, mut child) in children.into_iter().enumerate() {
        let status = child.wait().expect("failed to wait on child process");
        assert!(status.success(), "child {} failed with status {:?}", i, status);
    }

    let vault = Vault::load(&vault_path).expect("failed to load vault after concurrent writes");
    assert_eq!(
        vault.prompts.len(),
        count,
        "expected all {} concurrent prompts to be persisted, got {}",
        count,
        vault.prompts.len()
    );
    for i in 0..count {
        let slug = format!("concurrent-{}", i);
        assert!(
            vault.get_prompt(&slug).is_ok(),
            "missing prompt '{}' after concurrent writes",
            slug
        );
    }

    let _ = fs::remove_dir_all(&dir);
}
