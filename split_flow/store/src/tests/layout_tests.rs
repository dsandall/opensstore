use super::*;

fn ws(sub: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "sstore-layout-{}-{}",
        std::process::id(),
        sub.replace('/', "_")
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join(sub).join("split_flow")).unwrap();
    d
}

#[test]
fn modules_and_legacy_toolchains_layouts_resolve() {
    let m = ws("modules/opensstore");
    assert!(is_workspace(&m));
    assert_eq!(split_dir(&m), m.join("modules/opensstore/split_flow"));
    let t = ws("toolchains/opensstore");
    assert!(is_workspace(&t));
    assert_eq!(rel(&t), "toolchains/opensstore");
    let none = std::env::temp_dir().join("sstore-layout-none-dir");
    assert!(!is_workspace(&none));
    assert_eq!(rel(&none), "modules/opensstore");
}
