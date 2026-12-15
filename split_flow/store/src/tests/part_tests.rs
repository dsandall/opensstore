//! Unit tests for `part.rs`.

use super::*;

#[test]
fn device_drops_the_speed_grade() {
    assert_eq!(device("xc7a50tcpg236-1"), "xc7a50tcpg236");
    assert_eq!(device("xc7a100tcsg324-1"), "xc7a100tcsg324");
    assert_eq!(device("xc7k480tffg1156-2"), "xc7k480tffg1156");
    assert_eq!(device("XC7A35TCPG236-1L"), "xc7a35tcpg236");
    assert_eq!(device("xc7a50tcpg236"), "xc7a50tcpg236");
}

#[test]
fn family_comes_from_the_part_prefix() {
    assert_eq!(prjxray_family("xc7a50tcpg236-1").unwrap(), "artix7");
    assert_eq!(prjxray_family("xc7a100tcsg324-1").unwrap(), "artix7");
    assert_eq!(prjxray_family("xc7k480tffg1156-2").unwrap(), "kintex7");
    assert_eq!(prjxray_family("xc7z020clg400-1").unwrap(), "zynq7");
    assert_eq!(prjxray_family("xc7s50csga324-1").unwrap(), "spartan7");
    assert!(prjxray_family("xcku040-ffva1156-2-e").is_err());
}

#[test]
fn die_names_the_himbaechel_chipdb() {
    assert_eq!(die("xc7a50tcpg236-1"), "xc7a50t");
    assert_eq!(die("xc7a35tcpg236-1"), "xc7a50t");
    assert_eq!(die("xc7a100tcsg324-1"), "xc7a100t");
    assert_eq!(die("xc7k480tffg1156-2"), "xc7k480t");
    assert_eq!(die("xc7z020clg400-1"), "xc7z020");
    assert_eq!(die("xc7z007sclg400-1"), "xc7z010");
}
