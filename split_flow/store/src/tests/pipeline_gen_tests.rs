//! Unit tests for `pipeline_gen.rs`.

use super::*;

#[test]
fn chipdb_name_drops_speed_grade() {
    assert_eq!(part_chipdb_name("xc7a50tcpg236-1"), "xc7a50tcpg236.bin");
    assert_eq!(part_chipdb_name("xc7a100tcsg324-1"), "xc7a100tcsg324.bin");
    assert_eq!(part_chipdb_name("xc7a200tsbg484-2"), "xc7a200tsbg484.bin");
}

#[test]
fn boundary_contract_updates_only_on_change() {
    let td = std::env::temp_dir().join(format!("sstore-bc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&td);
    std::fs::create_dir_all(&td).unwrap();
    let manifest = td.join("boundary_manifest.json");
    let contract = td.join("merged").join("boundary_manifest.genA.json");
    std::fs::write(&manifest, b"{\"v\":1}").unwrap();
    // first build: contract absent -> copied ("updated", mk recipe semantics)
    assert_eq!(
        boundary_contract_sync(&manifest, &contract).unwrap(),
        "updated"
    );
    // same content -> untouched (mtime-stable: the drift guard must not retrigger)
    assert_eq!(
        boundary_contract_sync(&manifest, &contract).unwrap(),
        "unchanged"
    );
    // drifted manifest -> copied again
    std::fs::write(&manifest, b"{\"v\":2}").unwrap();
    assert_eq!(
        boundary_contract_sync(&manifest, &contract).unwrap(),
        "updated"
    );
    assert_eq!(std::fs::read(&contract).unwrap(), b"{\"v\":2}");
    let _ = std::fs::remove_dir_all(&td);
}
