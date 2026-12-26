//! `switchyard __exec` — the hidden first step of every command's process (R6/T3). The server
//! spawns this binary in the command's process group, with the command's environment and working
//! directory already set; the shim sets its resource limits, turns on `no_new_privs`, marks every
//! descriptor above stderr close-on-exec, and `execve`s the program by its absolute path — no `PATH` lookup, no shell. Doing this in a
//! separate image instead of a `pre_exec` hook keeps the crate free of `unsafe`; it needs no
//! database and no configuration.
//!
//! `switchyard __exec --nofile N --fsize N --as N --cpu N -- /abs/program arg…`
//! (`--as 0`: no address-space limit). On any failure it writes one line to stderr and exits
//! [`EXIT_SHIM_FAILED`].

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;

use nix::errno::Errno;
use nix::fcntl::{FcntlArg, FdFlag, fcntl};
use nix::sys::resource::{Resource, getrlimit, setrlimit};

/// The hidden subcommand's name (`argv[1]`).
pub const SUBCOMMAND: &str = "__exec";

/// The exit code when the shim itself fails (as a shell's "command not found").
pub const EXIT_SHIM_FAILED: i32 = 127;

/// The limits the shim applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub nofile: u64,
    pub fsize: u64,
    /// `0`: no limit.
    pub address_space: u64,
    pub cpu_seconds: u64,
}

impl Limits {
    /// The shim's arguments, up to and including `--`.
    pub fn to_args(self) -> Vec<String> {
        vec![
            SUBCOMMAND.to_owned(),
            "--nofile".into(),
            self.nofile.to_string(),
            "--fsize".into(),
            self.fsize.to_string(),
            "--as".into(),
            self.address_space.to_string(),
            "--cpu".into(),
            self.cpu_seconds.to_string(),
            "--".into(),
        ]
    }
}

/// Parses the arguments after `__exec`: the limits and the program's argv.
pub fn parse(args: &[std::ffi::OsString]) -> Result<(Limits, Vec<CString>), String> {
    let mut limits = Limits {
        nofile: 1024,
        fsize: u64::MAX,
        address_space: 0,
        cpu_seconds: u64::MAX,
    };
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].to_string_lossy();
        if flag == "--" {
            i += 1;
            break;
        }
        let value: u64 = args
            .get(i + 1)
            .and_then(|v| v.to_str())
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| format!("{flag} needs a number"))?;
        match flag.as_ref() {
            "--nofile" => limits.nofile = value,
            "--fsize" => limits.fsize = value,
            "--as" => limits.address_space = value,
            "--cpu" => limits.cpu_seconds = value,
            other => return Err(format!("unknown flag {other:?}")),
        }
        i += 2;
    }
    let argv = args[i.min(args.len())..]
        .iter()
        .map(|a| CString::new(a.as_bytes()).map_err(|_| "an argument contains NUL".to_owned()))
        .collect::<Result<Vec<_>, _>>()?;
    match argv.first() {
        Some(program) if program.as_bytes().starts_with(b"/") => Ok((limits, argv)),
        Some(_) => Err("the program must be an absolute path".to_owned()),
        None => Err("no program to run".to_owned()),
    }
}

/// Sets `resource` to `value` (soft and hard), never above the current hard limit — raising it
/// would fail without privileges, and lowering is all the shim is for.
fn limit(resource: Resource, value: u64) -> Result<(), String> {
    let (_, hard) = getrlimit(resource).map_err(|e| format!("getrlimit {resource:?}: {e}"))?;
    let value = value.min(hard);
    setrlimit(resource, value, value).map_err(|e| format!("setrlimit {resource:?}: {e}"))
}

fn apply(limits: Limits) -> Result<(), String> {
    limit(Resource::RLIMIT_CORE, 0)?;
    limit(Resource::RLIMIT_NOFILE, limits.nofile)?;
    limit(Resource::RLIMIT_FSIZE, limits.fsize)?;
    limit(Resource::RLIMIT_CPU, limits.cpu_seconds)?;
    if limits.address_space > 0 {
        limit(Resource::RLIMIT_AS, limits.address_space)?;
    }
    #[cfg(target_os = "linux")]
    nix::sys::prctl::set_no_new_privs().map_err(|e| format!("no_new_privs: {e}"))?;
    Ok(())
}

/// The directory listing this process's open descriptors.
#[cfg(target_os = "linux")]
const FD_DIR: &str = "/proc/self/fd";
#[cfg(not(target_os = "linux"))]
const FD_DIR: &str = "/dev/fd";

/// Marks every open descriptor above stderr close-on-exec, so the program gets only 0, 1 and 2.
/// The server opens its own descriptors with `CLOEXEC`, but whatever started the server (a CI
/// runner, cargo's jobserver, a supervisor) may have handed it one without, and `fork`+`exec`
/// passes that on to every command. Fails closed: a descriptor the shim cannot see or mark stops
/// the command.
fn close_inherited() -> Result<(), String> {
    // Collected first: the listing's own descriptor is open while it is read.
    let fds: Vec<i32> = std::fs::read_dir(FD_DIR)
        .map_err(|e| format!("listing {FD_DIR}: {e}"))?
        .map(|entry| {
            let entry = entry.map_err(|e| format!("listing {FD_DIR}: {e}"))?;
            entry
                .file_name()
                .to_str()
                .and_then(|n| n.parse().ok())
                .ok_or_else(|| format!("unexpected entry {:?} in {FD_DIR}", entry.file_name()))
        })
        .collect::<Result<_, String>>()?;
    for fd in fds.into_iter().filter(|fd| *fd > 2) {
        match fcntl(fd, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC)) {
            // The listing's own descriptor, closed by now.
            Ok(_) | Err(Errno::EBADF) => {}
            Err(e) => return Err(format!("close-on-exec for descriptor {fd}: {e}")),
        }
    }
    Ok(())
}

/// The shim's whole life: apply the limits and become the program. Returns only on failure,
/// with the exit code to use.
pub fn run(args: &[std::ffi::OsString]) -> i32 {
    let fail = |message: String| {
        eprintln!("switchyard {SUBCOMMAND}: {message}");
        EXIT_SHIM_FAILED
    };
    let (limits, argv) = match parse(args) {
        Ok(parsed) => parsed,
        Err(e) => return fail(e),
    };
    if let Err(e) = apply(limits).and_then(|()| close_inherited()) {
        return fail(e);
    }
    let env: Vec<CString> = std::env::vars_os()
        .filter_map(|(k, v)| {
            let mut kv = k.as_bytes().to_vec();
            kv.push(b'=');
            kv.extend_from_slice(v.as_bytes());
            CString::new(kv).ok()
        })
        .collect();
    let Some(program) = argv.first() else {
        return fail("no program to run".to_owned());
    };
    match nix::unistd::execve(program, &argv, &env) {
        Ok(never) => match never {},
        Err(e) => fail(format!("execve {}: {e}", program.to_string_lossy())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(args: &[&str]) -> Vec<std::ffi::OsString> {
        args.iter().map(Into::into).collect()
    }

    #[test]
    fn parses_what_to_args_writes() {
        let limits = Limits {
            nofile: 64,
            fsize: 1000,
            address_space: 0,
            cpu_seconds: 7,
        };
        let mut args = limits.to_args();
        args.remove(0);
        args.extend(["/bin/echo".to_owned(), "a b".to_owned()]);
        let args: Vec<std::ffi::OsString> = args.into_iter().map(Into::into).collect();
        let (parsed, argv) = parse(&args).unwrap();
        assert_eq!(parsed, limits);
        assert_eq!(argv, [c"/bin/echo".to_owned(), c"a b".to_owned()]);
    }

    #[test]
    fn refuses_a_relative_program_and_bad_flags() {
        assert!(parse(&os(&["--", "echo"])).is_err());
        assert!(parse(&os(&["--", ""])).is_err());
        assert!(parse(&os(&["--cpu", "x", "--", "/bin/echo"])).is_err());
        assert!(parse(&os(&["--evil", "1", "--", "/bin/echo"])).is_err());
        assert!(parse(&os(&["--"])).is_err());
    }
}
