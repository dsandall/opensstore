//! Unit tests for `config.rs`.

use super::*;

fn tempdir() -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!(
        "sstore-cfg-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn cwd_overlays_repo_root_per_key() {
    let root = tempdir();
    let cwd = tempdir();
    std::fs::write(
        root.join("sstore.toml"),
        "[oracle]\nvivado_version = \"2025.2\"\nhost = \"vivado-host\"\n",
    )
    .unwrap();
    std::fs::write(
        cwd.join("sstore.toml"),
        "# example override\n[oracle]\nvivado_version = \"2024.1\"\n",
    )
    .unwrap();
    let c = Config::load(&root, &cwd).unwrap();
    assert_eq!(c.get("oracle", "vivado_version"), Some("2024.1")); // cwd wins
    assert_eq!(c.get("oracle", "host"), Some("vivado-host")); // root fills the rest
    assert_eq!(c.get("oracle", "missing"), None);
}

#[test]
fn relative_paths_resolve_against_the_config_file() {
    let root = tempdir();
    let cwd = tempdir();
    std::fs::write(
        root.join("sstore.toml"),
        "[store]\nroot = \"shared/.sstore\"\n",
    )
    .unwrap();
    let c = Config::load(&root, &cwd).unwrap();
    assert_eq!(
        c.get_path("store", "root").unwrap(),
        root.join("shared/.sstore")
    );
    // absolute stays absolute
    std::fs::write(cwd.join("sstore.toml"), "[store]\nroot = \"/abs/store\"\n").unwrap();
    let c = Config::load(&root, &cwd).unwrap();
    assert_eq!(
        c.get_path("store", "root").unwrap(),
        PathBuf::from("/abs/store")
    );
}

#[test]
fn malformed_config_is_a_loud_error_never_a_silent_skip() {
    let root = tempdir();
    let cwd = tempdir();
    for bad in [
        "key_without_section = \"x\"\n",
        "[s]\nkey = \"unterminated\n",
        "[s]\nbare with spaces\n",
        "[s]\nkey = two words\n",
    ] {
        std::fs::write(cwd.join("sstore.toml"), bad).unwrap();
        assert!(Config::load(&root, &cwd).is_err(), "must reject: {bad:?}");
    }
    // comments + bare single tokens are fine
    std::fs::write(
        cwd.join("sstore.toml"),
        "[oracle]\nvivado_version = 2025.2  # bare token + comment\n",
    )
    .unwrap();
    let c = Config::load(&root, &cwd).unwrap();
    assert_eq!(c.get("oracle", "vivado_version"), Some("2025.2"));
}

/// Store-root precedence in ONE place: CLI flag > `[store] root`
/// > `<cwd>/.sstore`. Every store consumer (purge, resolve, hil, oracle) reaches the root
/// through this function.
#[test]
fn store_root_precedence_cli_then_config_then_project_default() {
    let root = tempdir();
    let cwd = tempdir();
    // no config: the project default
    let c = Config::load(&root, &cwd).unwrap();
    assert_eq!(resolve_store_root(None, &c, &cwd), cwd.join(".sstore"));
    // [store] root redirects the store (relative to the config file's dir)
    std::fs::write(
        cwd.join("sstore.toml"),
        "[store]\nroot = \"shared-store\"\n",
    )
    .unwrap();
    let c = Config::load(&root, &cwd).unwrap();
    assert_eq!(resolve_store_root(None, &c, &cwd), cwd.join("shared-store"));
    // the CLI flag beats the config
    let cli = PathBuf::from("/explicit/store");
    assert_eq!(resolve_store_root(Some(&cli), &c, &cwd), cli);
}
