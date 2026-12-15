//! runner.rs — THE shell boundary (process-boundary interop, no PyO3). Every subprocess the
//! crate spawns goes through here: the typed `Cmd` builder over duct, the warm bind
//! container, the throwaway docker-sh convention, and the shared host/docker probes. Pipeline
//! modules hold NO duct calls and NO plumbing argv/env literals — they compose tool
//! invocations and make decisions.
//!
//! Subprocesses inherit this process's cwd — the example dir `sstore` is invoked from.

use std::path::{Path, PathBuf};

pub struct Run {
    pub ok: bool,
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

/// A typed command: program + args + env + optional cwd, executed captured (stdout as
/// BYTES — an AST dump must not be lossily decoded; stderr as text, diagnostics only),
/// streamed to the console, or with stdout+stderr redirected to a file (the
/// nextpnr route log). A non-zero exit is DATA (`Run.ok` / the returned code), never an
/// io::Error.
pub struct Cmd {
    program: String,
    args: Vec<String>,
    envs: Vec<(String, String)>,
    cwd: Option<PathBuf>,
}

impl Cmd {
    pub fn new(program: impl Into<String>) -> Cmd {
        Cmd {
            program: program.into(),
            args: Vec::new(),
            envs: Vec::new(),
            cwd: None,
        }
    }

    pub fn arg(mut self, a: impl Into<String>) -> Cmd {
        self.args.push(a.into());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Cmd
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    #[allow(dead_code)] // typed-builder surface; first users land with the adapter layer
    pub fn env(mut self, k: impl Into<String>, v: impl Into<String>) -> Cmd {
        self.envs.push((k.into(), v.into()));
        self
    }

    pub fn envs(mut self, envs: &[(String, String)]) -> Cmd {
        self.envs.extend(envs.iter().cloned());
        self
    }

    #[allow(dead_code)] // typed-builder surface; first users land with the adapter layer
    pub fn cwd(mut self, dir: impl Into<PathBuf>) -> Cmd {
        self.cwd = Some(dir.into());
        self
    }

    fn expr(&self) -> duct::Expression {
        let mut e = duct::cmd(&self.program, &self.args).unchecked();
        for (k, v) in &self.envs {
            e = e.env(k, v);
        }
        if let Some(d) = &self.cwd {
            e = e.dir(d);
        }
        e
    }

    pub fn run_captured(&self) -> std::io::Result<Run> {
        let out = self.expr().stdout_capture().stderr_capture().run()?;
        Ok(Run {
            ok: out.status.success(),
            code: out.status.code(),
            stdout: out.stdout,
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    pub fn run_streamed(&self) -> std::io::Result<(bool, Option<i32>)> {
        let out = self.expr().run()?;
        Ok((out.status.success(), out.status.code()))
    }

    /// stdout+stderr interleaved into `out` (the route log).
    pub fn run_to_file(&self, out: &Path) -> std::io::Result<Option<i32>> {
        let r = self.expr().stderr_to_stdout().stdout_path(out).run()?;
        Ok(r.status.code())
    }

    /// Streamed with a uniform failure shape:
    /// "<label> failed (rc=…)" / "cannot spawn <label>: …".
    pub fn run_step(&self, label: &str) -> Result<(), String> {
        match self.run_streamed() {
            Ok((true, _)) => Ok(()),
            Ok((false, code)) => Err(format!("{label} failed (rc={code:?})")),
            Err(e) => Err(format!("cannot spawn {label}: {e}")),
        }
    }
}

// ── the docker conventions ──────────────────────────────────────────────────────────────────

/// One warm container reused across all bind docker stages: each `docker run
/// --rm` costs ~0.65 s of startup, a bind fires several, so ONE detached container is
/// exec'd into per stage and torn down at scope exit — INCLUDING error paths (Drop is
/// Rust's atexit). Host uid so container stages stop writing root-owned files into build/
/// (they blocked every later host-side writer with EACCES); HOME=/tmp for yosys/abc.
pub struct WarmContainer {
    id: String,
    pub workdir: String,
    native_cwd: Option<PathBuf>,
    native_root: PathBuf,
    native_prjxray: String,
}

impl WarmContainer {
    pub fn start(
        root: &Path,
        prjxray: &str,
        workdir: &str,
        img: &str,
    ) -> Result<WarmContainer, String> {
        if crate::exec::runtime::current().bulk().is_native() {
            let rel = workdir.strip_prefix("/repo/").unwrap_or("");
            return Ok(WarmContainer {
                id: String::new(),
                workdir: workdir.to_string(),
                native_cwd: Some(root.join(rel)),
                native_root: root.to_path_buf(),
                native_prjxray: prjxray.to_string(),
            });
        }
        let mut c = Cmd::new("docker").args(["run", "-d", "--entrypoint", "/bin/sh"]);
        if let Some(ug) = host_uid_gid() {
            c = c.args(["-u".to_string(), ug]);
        }
        let r = c
            .args([
                "-e",
                "HOME=/tmp",
                "-v",
                &format!("{}:/repo", root.display()),
                "-v",
                &format!("{prjxray}:/prjxray-db:ro"),
                "-w",
                workdir,
                img,
                "-c",
                "sleep infinity",
            ])
            .run_captured()
            .map_err(|e| format!("cannot start warm container: {e}"))?;
        if !r.ok {
            return Err(format!(
                "warm container failed to start: {}",
                r.stderr.trim()
            ));
        }
        Ok(WarmContainer {
            id: String::from_utf8_lossy(&r.stdout).trim().to_string(),
            workdir: workdir.to_string(),
            native_cwd: None,
            native_root: root.to_path_buf(),
            native_prjxray: prjxray.to_string(),
        })
    }

    pub fn sh(&self, what: &str, script: &str) -> Result<(), String> {
        if let Some(cwd) = &self.native_cwd {
            let script = script
                .replace("/prjxray-db", &self.native_prjxray)
                .replace("/repo", &self.native_root.to_string_lossy());
            return Cmd::new("/bin/sh")
                .args(["-c", &script])
                .env("PATH", crate::exec::runtime::current().native_path())
                .cwd(cwd)
                .run_step(what);
        }
        match Cmd::new("docker")
            .args([
                "exec",
                "-w",
                &self.workdir,
                &self.id,
                "/bin/sh",
                "-c",
                script,
            ])
            .run_streamed()
        {
            Ok((true, _)) => Ok(()),
            Ok((false, code)) => Err(format!("{what} failed in container (rc={code:?})")),
            Err(e) => Err(format!("cannot docker exec for {what}: {e}")),
        }
    }

    /// docker-exec with explicit env (-e K=V) and argv, output to a file — the in-image
    /// nextpnr fallback's shape.
    pub fn exec_to_file(
        &self,
        envs: &[(String, String)],
        argv: &[String],
        out: &Path,
    ) -> std::io::Result<Option<i32>> {
        let mut c = Cmd::new("docker").args(["exec", "-w", &self.workdir]);
        for (k, v) in envs {
            c = c.args(["-e".to_string(), format!("{k}={v}")]);
        }
        c.arg(&self.id).args(argv.iter().cloned()).run_to_file(out)
    }
}

impl Drop for WarmContainer {
    fn drop(&mut self) {
        if self.native_cwd.is_some() {
            return;
        }
        let _ = Cmd::new("docker")
            .args(["rm", "-f", &self.id])
            .run_captured();
    }
}

/// Streamed throwaway container with additional explicit mounts.  Native mode ignores the
/// mount spellings and runs in the host workspace; callers therefore put the host plugin path
/// directly in their native-mode command string.
pub fn docker_sh_mounts(
    image: &str,
    mounts: &[String],
    native_root: &str,
    docker_workdir: &str,
    label: &str,
    script: String,
) -> Result<(), String> {
    if crate::exec::runtime::current().bulk().is_native() {
        let rel = docker_workdir.strip_prefix("/repo/").unwrap_or("");
        return Cmd::new("/bin/sh")
            .args(["-c", &script])
            .env("PATH", crate::exec::runtime::current().native_path())
            .cwd(Path::new(native_root).join(rel))
            .run_step(label);
    }
    docker_run_cmd(image, mounts, docker_workdir, &script).run_step(label)
}

fn docker_run_cmd(image: &str, mounts: &[String], workdir: &str, script: &str) -> Cmd {
    let mut c = Cmd::new("docker").args(["run", "--rm", "--entrypoint", "/bin/sh"]);
    if let Some(ug) = host_uid_gid() {
        c = c.args(["-u".to_string(), ug]);
    }
    c = c.args(["-e", "HOME=/tmp"]);
    for m in mounts {
        c = c.args(["-v".to_string(), m.clone()]);
    }
    c.args(["-w", workdir, image, "-c", script])
}

/// Host uid:gid so containers write build/ as us (root-owned residue blocked every later
/// host-side writer with EACCES). Best-effort: None omits `-u` (throwaway temp dirs only).
pub fn host_uid_gid() -> Option<String> {
    let uid = Cmd::new("id").arg("-u").run_captured().ok()?;
    let gid = Cmd::new("id").arg("-g").run_captured().ok()?;
    if uid.ok && gid.ok {
        Some(format!(
            "{}:{}",
            String::from_utf8_lossy(&uid.stdout).trim(),
            String::from_utf8_lossy(&gid.stdout).trim()
        ))
    } else {
        None
    }
}

// ── shared host/docker probes ───────────────────────────────────────────────────────────────

/// Image id of a tag; None when docker/tag is unavailable. Callers that record "" on
/// failure map None themselves.
pub fn docker_image_id(tag: &str) -> Option<String> {
    // inside the toolchain image there is no docker; its own tag answers with the ID the
    // launcher started it from. Any other tag (e.g. the oracle's) is still a real probe.
    if let Some(id) = crate::exec::runtime::in_image_id() {
        if tag == crate::exec::runtime::current().image() {
            return Some(id.to_string());
        }
    }
    let r = Cmd::new("docker")
        .args(["image", "inspect", "-f", "{{.Id}}", tag])
        .run_captured()
        .ok()?;
    if r.ok {
        Some(String::from_utf8_lossy(&r.stdout).trim().to_string())
    } else {
        None
    }
}

/// This host's name (HOSTNAME env, else the hostname binary) — provenance records only.
pub fn hostname() -> Option<String> {
    if let Ok(h) = std::env::var("HOSTNAME") {
        if !h.is_empty() {
            return Some(h);
        }
    }
    let r = Cmd::new("hostname").run_captured().ok().filter(|r| r.ok)?;
    Some(String::from_utf8_lossy(&r.stdout).trim().to_string())
}
