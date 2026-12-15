//! Unit tests for `runtime.rs`.
//!
//! runtime.toml is REAL TOML (parsed via the shared `opensstore-contract` type + the
//! `toml` crate), so values are QUOTED and paths are ABSOLUTE — exactly what the
//! launcher's writer emits.

use super::*;

fn write(name: &str, body: &str) -> (PathBuf, PathBuf) {
    let d = std::env::temp_dir().join(format!("sstore-runtime-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join("runtime.toml");
    std::fs::write(&p, body).unwrap();
    (d, p)
}

const NATIVE_TOOLS: &str = "[tools.yosys]\nbackend = \"native\"\nbinary = \"/opt/bin/yosys\"\n\
    [tools.nextpnr]\nbackend = \"native\"\nbinary = \"/opt/bin/nextpnr\"\npython_home = \"/opt/py\"\n\
    [tools.fasm2frames]\nbackend = \"native\"\nbinary = \"/opt/bin/fasm2frames\"\npython = \"/opt/bin/python\"\n\
    [tools.xc7frames2bit]\nbackend = \"native\"\nbinary = \"/opt/bin/frames2bit\"\n\
    [data]\nchipdb = \"/db/chipdb\"\nprjxray_db = \"/db/prjxray\"\n[release]\nmanifest = \"/m/manifest.json\"\n";

#[test]
fn native_config_parses_and_keeps_its_absolute_paths() {
    let (_d, p) = write(
        "native",
        &format!("[execution]\nworkspace = \"/repo\"\n{NATIVE_TOOLS}"),
    );
    let c = RuntimeConfig::load(&p).unwrap();
    assert_eq!(c.bulk().backend, ExecutionMode::Native);
    assert_eq!(c.workspace, PathBuf::from("/repo"));
    assert_eq!(c.release_manifest, Some(PathBuf::from("/m/manifest.json")));
    // the two python concerns land on their OWN tools and never cross
    let f2f = c.tool(ToolId::Fasm2Frames);
    let npnr = c.tool(ToolId::Nextpnr);
    assert_eq!(f2f.python.as_deref(), Some("/opt/bin/python")); // the interpreter that RUNS it
    assert_eq!(f2f.python_home, None);
    assert_eq!(npnr.python_home.as_deref(), Some("/opt/py")); // its EMBEDDED stdlib
    assert_eq!(npnr.python, None);
}

#[test]
fn backends_are_per_tool_not_global() {
    // shape a single global `mode` could not express: containerized yosys
    // alongside a host nextpnr.
    let (_d, p) = write(
        "hybrid",
        "[execution]\nworkspace = \"/repo\"\n\
         [tools.yosys]\nbackend = \"container\"\nimage = \"opensstore:debian-trixie\"\n\
         [tools.nextpnr]\nbackend = \"native\"\nbinary = \"/opt/bin/nextpnr\"\n\
         [tools.fasm2frames]\nbackend = \"container\"\n\
         [tools.xc7frames2bit]\nbackend = \"container\"\n\
         [data]\nchipdb = \"/db/chipdb\"\nprjxray_db = \"/db/prjxray\"\n",
    );
    let c = RuntimeConfig::load(&p).unwrap();
    assert!(c.tool(ToolId::Nextpnr).is_native());
    assert!(c.tool(ToolId::Yosys).is_container());
    assert_eq!(c.bulk().backend, ExecutionMode::Container); // the validated one-unit backend
    assert_eq!(c.image(), "opensstore:debian-trixie");
    // a container binary defaults to the tool's own name (resolved on the image's PATH), and
    // the bitgen tools INHERIT the bulk image stated once on yosys
    assert_eq!(
        c.tool(ToolId::Fasm2Frames).binary_for(ToolId::Fasm2Frames),
        "fasm2frames"
    );
    assert_eq!(
        c.tool(ToolId::Fasm2Frames).image.as_deref(),
        Some("opensstore:debian-trixie")
    );
    // only native-backend tools contribute to the host PATH
    assert!(c.native_path().starts_with("/opt/bin:"));
}

#[test]
fn bulk_tools_may_not_straddle_backends() {
    // runner.rs runs yosys + the bitgen pair as ONE unit (one warm container, one bitgen
    // shell string), so this config is unexecutable — it must fail loudly at load, not
    // silently apply yosys's spelling to a native fasm2frames (the bug the flat `mode`
    // view invited).
    let (_d, p) = write(
        "straddle",
        "[execution]\nworkspace = \"/repo\"\n\
         [tools.yosys]\nbackend = \"container\"\nimage = \"opensstore:debian-trixie\"\n\
         [tools.nextpnr]\nbackend = \"native\"\nbinary = \"/opt/bin/nextpnr\"\n\
         [tools.fasm2frames]\nbackend = \"native\"\nbinary = \"/opt/bin/fasm2frames\"\n\
         [tools.xc7frames2bit]\nbackend = \"container\"\n\
         [data]\nchipdb = \"/db/chipdb\"\nprjxray_db = \"/db/prjxray\"\n",
    );
    let err = RuntimeConfig::load(&p).unwrap_err();
    assert!(
        err.contains("one unit") || err.contains("straddle"),
        "{err}"
    );
}

#[test]
fn a_stray_key_like_the_obsolete_execution_mode_is_refused() {
    let (_d, p) = write(
        "stale",
        &format!("[execution]\nmode = \"native\"\nworkspace = \"/repo\"\n{NATIVE_TOOLS}"),
    );
    let err = RuntimeConfig::load(&p).unwrap_err();
    // deny_unknown_fields: a stale/unplanned key fails loudly
    assert!(
        err.contains("mode") || err.contains("unknown field"),
        "{err}"
    );
}

#[test]
fn a_native_tool_must_name_its_binary() {
    let (_d, p) = write(
        "nobin",
        "[execution]\nworkspace = \"/repo\"\n\
         [tools.yosys]\nbackend = \"native\"\n\
         [tools.nextpnr]\nbackend = \"native\"\nbinary = \"/opt/bin/nextpnr\"\n\
         [tools.fasm2frames]\nbackend = \"container\"\n\
         [tools.xc7frames2bit]\nbackend = \"container\"\n\
         [data]\nchipdb = \"/db/chipdb\"\nprjxray_db = \"/db/prjxray\"\n",
    );
    let err = RuntimeConfig::load(&p).unwrap_err();
    assert!(
        err.contains("[tools.yosys]") && err.contains("binary"),
        "{err}"
    );
}
