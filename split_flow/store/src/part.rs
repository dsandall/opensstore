//! A Xilinx 7-series part name and what the split flow derives from it: the device (the
//! chipdb's name) and the prjxray-db family directory (bitgen's database).

/// The device a part names: the part without its speed grade (`xc7a100tcsg324-1` →
/// `xc7a100tcsg324`), which is how chipdbs are named (shortshift's chipdb packages too).
pub fn device(part: &str) -> String {
    part.split('-').next().unwrap_or(part).to_ascii_lowercase()
}

/// The die a part is built on, which names a himbaechel chipdb (one per die, not per
/// package): `xc7a50tcpg236-1` → `xc7a50t`. Parts sold on a bigger die use that die's chipdb,
/// as nextpnr-himbaechel does itself (xc7a35t → xc7a50t; shortshift's chipdb::die).
pub fn die(part: &str) -> String {
    let p = part.to_ascii_lowercase();
    let b = p.as_bytes();
    let d = ["xc7z007s", "xc7z012s", "xc7z014s"]
        .iter()
        .find(|z| p.starts_with(*z))
        .map(|z| z.to_string())
        .unwrap_or_else(|| {
            // xc7vx<digits>t? | xc7[azks]<digits>t?
            let start = if p.starts_with("xc7vx") { 5 } else { 4 };
            let mut end = start.min(b.len());
            while end < b.len() && b[end].is_ascii_digit() {
                end += 1;
            }
            if end < b.len() && b[end] == b't' {
                end += 1;
            }
            p[..end].to_string()
        });
    match d.as_str() {
        "xc7a35t" => "xc7a50t",
        "xc7z007s" => "xc7z010",
        "xc7z035" => "xc7z045",
        "xc7s75" => "xc7s100",
        other => other,
    }
    .to_string()
}

/// The prjxray-db family directory holding `part`'s bitstream database.
pub fn prjxray_family(part: &str) -> Result<&'static str, String> {
    let d = device(part);
    for (prefix, family) in [
        ("xc7a", "artix7"),
        ("xc7k", "kintex7"),
        ("xc7z", "zynq7"),
        ("xc7s", "spartan7"),
    ] {
        if d.starts_with(prefix) {
            return Ok(family);
        }
    }
    Err(format!(
        "part {part}: not a 7-series part prjxray-db covers (xc7a/xc7k/xc7z/xc7s)"
    ))
}

#[cfg(test)]
#[path = "tests/part_tests.rs"]
mod tests;
