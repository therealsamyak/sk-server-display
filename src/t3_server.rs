//! Runs a private T3 Code server through the official `t3` CLI.
//!
//! The server listens on loopback only and keeps its data apart from `~/.t3`,
//! because T3 Code allows one server for each data directory.

use std::{
    ffi::{OsStr, OsString},
    io::{self, BufRead as _, BufReader},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, ExitStatus, Stdio},
    sync::mpsc::{self, RecvTimeoutError},
    time::{Duration, Instant},
};

use anyhow::{Context as _, bail, ensure};
use url::{Host, Url};

/// Time for the first start, which creates the database.
const READY_TIMEOUT: Duration = Duration::from_secs(60);
/// T3 Code can use five seconds to shut down before its launcher cleans up.
#[cfg(unix)]
const STOP_GRACE: Duration = Duration::from_secs(10);
/// A Windows process without a console has no stop signal to wait for.
#[cfg(windows)]
const STOP_GRACE: Duration = Duration::ZERO;
/// Time for the CLI to exit after it closes its output.
const EXIT_GRACE: Duration = Duration::from_secs(10);
/// T3 Code's exit code when another server owns the data directory.
const DATA_DIR_OWNED_EXIT_CODE: i32 = 78;
const PAIRING_URL_PREFIX: &str = "Pairing URL: ";

/// Inherited settings that could publish the server, fix its port, or replace
/// the pairing output that `start` reads.
const REMOVED_ENVIRONMENT: [&str; 10] = [
    "T3CODE_BOOTSTRAP_FD",
    "T3CODE_PORT",
    "T3CODE_LAN",
    "T3CODE_HOST",
    "T3CODE_TAILSCALE_SERVE_PORT",
    "T3CODE_TAILSCALE_SERVE",
    "T3CODE_TRACE_FILE",
    "T3_BOOT_SERVICE_UNIT",
    "T3_SERVICE_LAUNCHER_CONTEXT",
    "VITE_DEV_SERVER_URL",
];

/// Runs the CLI until standard input closes, then stops it and returns its
/// status. The input also closes when this app is killed, so no server stays
/// behind to block the next start.
#[cfg(unix)]
const SUPERVISOR_SCRIPT: &str =
    r#""$@" & pid=$!; exec >&-; read -r _; kill -TERM "$pid"; wait "$pid""#;

/// A running T3 Code server. Dropping it stops the server and its processes.
///
/// This type has no `Debug` output because the URL contains a credential.
pub struct Server {
    #[cfg(test)]
    url: String,
    _processes: ServerProcesses,
    output: std::thread::JoinHandle<()>,
}

impl Server {
    /// The supervisor can outlive the server. Its output pipe closes when T3 exits.
    pub fn is_running(&self) -> bool {
        !self.output.is_finished()
    }

    /// Returns the browser URL that signs in to the T3 Code server.
    ///
    /// The URL contains a one-time token that expires five minutes after the
    /// start. Do not log it.
    #[cfg(test)]
    pub fn url(&self) -> &str {
        &self.url
    }
}

pub fn program() -> anyhow::Result<PathBuf> {
    find_t3_command(t3_command_dirs()).context(
        "could not find the `t3` command. Install T3 Code from https://t3.codes, then try again",
    )
}

pub fn data_dir() -> anyhow::Result<PathBuf> {
    Ok(dirs::data_local_dir()
        .context("could not find the user data directory")?
        .join("server-status-display")
        .join("t3-server"))
}

pub fn start() -> anyhow::Result<Server> {
    let program = program()?;
    let data_dir = data_dir()?;
    let mut directory = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        directory.mode(0o700);
    }
    directory
        .recursive(true)
        .create(&data_dir)
        .with_context(|| format!("could not create {}", data_dir.display()))?;
    start_t3_command(
        program.as_os_str(),
        &t3_serve_args(&data_dir),
        &data_dir,
        READY_TIMEOUT,
    )
}

fn t3_serve_args(data_dir: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["serve", "--mode", "web", "--host", "127.0.0.1"]
        .map(OsString::from)
        .into();
    args.extend(["--base-dir".into(), data_dir.into()]);
    args
}

/// Lists `PATH`, then the folders that T3 Code installs to. Desktop launchers
/// often start apps without those folders in `PATH`.
fn t3_command_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    if let Some(home) = dirs::home_dir() {
        dirs.extend([home.join(".local/bin"), home.join(".t3/bin")]);
    }
    dirs
}

fn find_t3_command(dirs: Vec<PathBuf>) -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["t3.exe", "t3.cmd"]
    } else {
        &["t3"]
    };
    dirs.iter()
        // A relative entry would run a program from the current directory.
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| names.iter().map(|name| dir.join(name)))
        .find(|path| path.is_file())
}

fn start_t3_command(
    program: &OsStr,
    args: &[OsString],
    current_dir: &Path,
    ready_timeout: Duration,
) -> anyhow::Result<Server> {
    let (mut processes, stdout) = ServerProcesses::spawn(program, args, current_dir)?;
    let (url_sender, url) = mpsc::channel();
    let output = std::thread::spawn(move || read_t3_output(stdout, url_sender));
    match url.recv_timeout(ready_timeout) {
        Ok(url) => {
            check_pairing_url(&url)?;
            Ok(Server {
                #[cfg(test)]
                url,
                _processes: processes,
                output,
            })
        }
        Err(RecvTimeoutError::Timeout) => {
            bail!("T3 Code was not ready after {ready_timeout:?}")
        }
        Err(RecvTimeoutError::Disconnected) => {
            let status = processes.stop(EXIT_GRACE);
            if status.and_then(|status| status.code()) == Some(DATA_DIR_OWNED_EXIT_CODE) {
                bail!(
                    "another T3 Code server already uses {}",
                    current_dir.display()
                );
            }
            // The output can contain credentials, so report only the status.
            match status {
                Some(status) => bail!("T3 Code stopped before it was ready ({status})"),
                None => bail!("T3 Code stopped before it was ready"),
            }
        }
    }
}

/// Sends the pairing URL, then discards the output so the pipe never fills.
fn read_t3_output(stdout: ChildStdout, url_sender: mpsc::Sender<String>) {
    let mut stdout = BufReader::new(stdout);
    let mut line = Vec::new();
    while matches!(stdout.read_until(b'\n', &mut line), Ok(length) if length > 0) {
        if let Some(url) = String::from_utf8_lossy(&line).strip_prefix(PAIRING_URL_PREFIX) {
            // The caller stops listening after the deadline.
            url_sender.send(url.trim().to_owned()).ok();
            break;
        }
        line.clear();
    }
    io::copy(&mut stdout, &mut io::sink()).ok();
}

/// Accepts only a loopback pairing URL. Errors never include the URL.
fn check_pairing_url(url: &str) -> anyhow::Result<()> {
    let url = Url::parse(url)
        .ok()
        .context("T3 Code printed an invalid pairing URL")?;
    let loopback = match url.host() {
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        Some(Host::Domain(domain)) => domain == "localhost",
        None => false,
    };
    ensure!(
        url.scheme() == "http" && loopback,
        "T3 Code did not listen on loopback only"
    );
    ensure!(
        url.path() == "/pair"
            && url
                .fragment()
                .and_then(|fragment| fragment.strip_prefix("token="))
                .is_some_and(|token| !token.is_empty()),
        "T3 Code printed a pairing URL without a token"
    );
    Ok(())
}

/// The CLI and every process that it starts.
struct ServerProcesses {
    child: Option<Child>,
    #[cfg(windows)]
    job: Option<std::os::windows::io::OwnedHandle>,
}

impl ServerProcesses {
    fn spawn(
        program: &OsStr,
        args: &[OsString],
        current_dir: &Path,
    ) -> anyhow::Result<(Self, ChildStdout)> {
        #[cfg(unix)]
        let mut command = {
            use std::os::unix::process::CommandExt as _;
            let mut command = Command::new("/bin/sh");
            command
                .args(["-c", SUPERVISOR_SCRIPT, "t3-supervisor"])
                .arg(program)
                .stdin(Stdio::piped())
                .process_group(0);
            command
        };
        #[cfg(windows)]
        let mut command = {
            use std::os::windows::process::CommandExt as _;
            let mut command = Command::new(program);
            // CREATE_NO_WINDOW: do not open a console window.
            command.stdin(Stdio::null()).creation_flags(0x0800_0000);
            command
        };
        for name in REMOVED_ENVIRONMENT {
            command.env_remove(name);
        }
        #[cfg(windows)]
        let job = create_kill_on_close_job().context("could not create the T3 Code job")?;
        let mut child = command
            .args(args)
            .current_dir(current_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("could not start T3 Code")?;
        let stdout = child.stdout.take();
        #[cfg(windows)]
        if let Err(error) = assign_child_to_job(&job, &child) {
            child.kill().ok();
            child.wait().ok();
            return Err(error).context("could not add T3 Code to its job");
        }
        let processes = Self {
            child: Some(child),
            #[cfg(windows)]
            job: Some(job),
        };
        Ok((processes, stdout.context("T3 Code has no output pipe")?))
    }

    /// Stops the server, then kills every process that is still running after
    /// the grace period. Returns the exit status on the first call.
    fn stop(&mut self, grace: Duration) -> Option<ExitStatus> {
        let mut child = self.child.take()?;
        #[cfg(unix)]
        let group = rustix::process::Pid::from_child(&child);
        // On Unix, this tells the supervisor to stop the server.
        drop(child.stdin.take());
        let deadline = Instant::now() + grace;
        while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        #[cfg(unix)]
        if let Err(error) =
            rustix::process::kill_process_group(group, rustix::process::Signal::KILL)
            && error != rustix::io::Errno::SRCH
        {
            log::debug!("could not stop the T3 Code process group: {error}");
        }
        // Closing the job kills every process in it.
        #[cfg(windows)]
        drop(self.job.take());
        child.wait().ok()
    }
}

impl Drop for ServerProcesses {
    fn drop(&mut self) {
        self.stop(STOP_GRACE);
    }
}

/// Creates a job that kills its processes when this app closes it or exits.
#[cfg(windows)]
#[expect(unsafe_code, reason = "std has no Windows job objects")]
fn create_kill_on_close_job() -> anyhow::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
    use windows::{
        Win32::{
            Foundation::HANDLE,
            System::JobObjects::{
                CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject,
            },
        },
        core::PCWSTR,
    };

    // SAFETY: The call takes no attributes and no name.
    let job = unsafe { CreateJobObjectW(None, PCWSTR::null()) }?;
    // SAFETY: The new handle is valid, and nothing else owns it.
    let job = unsafe { OwnedHandle::from_raw_handle(job.0) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: The job handle is open, and the pointer and size describe `limits`.
    unsafe {
        SetInformationJobObject(
            HANDLE(job.as_raw_handle()),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )
    }?;
    Ok(job)
}

/// Adds the CLI to the job. The processes that it starts then join the job too.
#[cfg(windows)]
#[expect(unsafe_code, reason = "std has no Windows job objects")]
fn assign_child_to_job(
    job: &std::os::windows::io::OwnedHandle,
    child: &Child,
) -> anyhow::Result<()> {
    use std::os::windows::io::AsRawHandle as _;
    use windows::Win32::{Foundation::HANDLE, System::JobObjects::AssignProcessToJobObject};

    // SAFETY: Both handles stay open during the call.
    unsafe {
        AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(child.as_raw_handle()))
    }?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t3_server_arguments_select_loopback_and_private_data() {
        let args = t3_serve_args(Path::new("data"));
        assert_eq!(
            args,
            [
                "serve",
                "--mode",
                "web",
                "--host",
                "127.0.0.1",
                "--base-dir",
                "data"
            ]
        );
    }

    #[test]
    fn pairing_url_must_use_loopback_and_have_a_token() {
        for url in [
            "http://127.0.0.1:3773/pair#token=SECRET",
            "http://[::1]:3773/pair#token=SECRET",
            "http://localhost:3773/pair#token=SECRET",
        ] {
            check_pairing_url(url).unwrap();
        }
        for url in [
            "http://192.0.2.10:3773/pair#token=SECRET",
            "http://localhost.example.com/pair#token=SECRET",
            "https://127.0.0.1:3773/pair#token=SECRET",
            "http://127.0.0.1:3773/#token=SECRET",
            "http://127.0.0.1:3773/pair#token=",
            "SECRET",
        ] {
            let error = check_pairing_url(url).unwrap_err();
            assert!(!format!("{error:#}").contains("SECRET"), "{error:#}");
        }
    }

    #[test]
    fn t3_command_is_found_only_in_absolute_folders() {
        let dir = tempfile::tempdir().unwrap();
        let name = if cfg!(windows) { "t3.cmd" } else { "t3" };
        let command = dir.path().join(name);
        assert_eq!(find_t3_command(vec![dir.path().into()]), None);
        std::fs::write(&command, "").unwrap();
        assert_eq!(
            find_t3_command(vec![PathBuf::from("."), dir.path().into()]),
            Some(command)
        );
    }

    #[cfg(unix)]
    mod processes {
        use super::*;

        const READY: &str = "echo 'T3 Code server is ready.'; \
             echo 'Pairing URL: http://127.0.0.1:3773/pair#token=SECRET';";

        /// Runs a shell script in place of the T3 Code CLI.
        fn start_fake_t3(script: &str, dir: &Path, timeout: Duration) -> anyhow::Result<Server> {
            start_t3_command(
                OsStr::new("/bin/sh"),
                &["-c".into(), script.into()],
                dir,
                timeout,
            )
        }

        fn wait_until(mut done: impl FnMut() -> bool) -> bool {
            (0..250).any(|_| {
                let done = done();
                if !done {
                    std::thread::sleep(Duration::from_millis(20));
                }
                done
            })
        }

        /// A stopped process can remain a zombie until its adopter reaps it.
        fn process_has_stopped(pid_file: &Path) -> bool {
            let pid = std::fs::read_to_string(pid_file).unwrap();
            let state = Command::new("ps")
                .args(["-o", "state=", "-p", pid.trim()])
                .output()
                .unwrap();
            let state = String::from_utf8_lossy(&state.stdout);
            state.trim().is_empty() || state.trim().starts_with('Z')
        }

        #[test]
        fn dropping_the_server_stops_it_and_its_children() {
            let dir = tempfile::tempdir().unwrap();
            // The child ignores the stop signal, so only the group kill ends it.
            let script = format!(
                "trap 'echo stopped > stopped; exit 0' TERM; \
                 (trap '' TERM; exec sleep 60) & echo $! > child; {READY} \
                 while :; do sleep 0.05; done"
            );
            let server = start_fake_t3(&script, dir.path(), Duration::from_secs(10)).unwrap();
            assert_eq!(server.url(), "http://127.0.0.1:3773/pair#token=SECRET");
            let child = dir.path().join("child");
            assert!(!process_has_stopped(&child));
            drop(server);
            assert!(dir.path().join("stopped").exists(), "no graceful stop");
            assert!(wait_until(|| process_has_stopped(&child)));
        }

        #[test]
        fn server_stops_when_this_app_is_killed() {
            let dir = tempfile::tempdir().unwrap();
            let script = format!("echo $$ > server; {READY} exec sleep 60");
            let mut server = start_fake_t3(&script, dir.path(), Duration::from_secs(10)).unwrap();
            // The system closes this pipe when the app exits for any reason.
            let child = server._processes.child.as_mut().unwrap();
            drop(child.stdin.take());
            assert!(wait_until(|| process_has_stopped(
                &dir.path().join("server")
            )));
        }

        #[test]
        fn output_after_the_pairing_url_does_not_block_the_server() {
            let dir = tempfile::tempdir().unwrap();
            let script =
                format!("{READY} head -c 1000000 /dev/zero; echo done > written; exec sleep 60");
            let _server = start_fake_t3(&script, dir.path(), Duration::from_secs(10)).unwrap();
            assert!(wait_until(|| dir.path().join("written").exists()));
        }

        #[test]
        fn early_exit_reports_the_status_without_the_output() {
            let dir = tempfile::tempdir().unwrap();
            let start = |script| {
                let error = start_fake_t3(script, dir.path(), Duration::from_secs(10))
                    .err()
                    .unwrap();
                format!("{error:#}")
            };
            let error = start("echo SECRET; echo SECRET >&2; exit 3");
            assert!(error.contains("exit status: 3"), "{error}");
            assert!(!error.contains("SECRET"), "{error}");
            let error = start("exit 78");
            assert!(error.contains("another T3 Code server"), "{error}");
        }

        #[test]
        fn server_that_is_never_ready_is_stopped() {
            let dir = tempfile::tempdir().unwrap();
            let error = start_fake_t3(
                "echo $$ > server; exec sleep 60",
                dir.path(),
                Duration::from_secs(1),
            )
            .err()
            .unwrap();
            assert!(error.to_string().contains("not ready"), "{error:#}");
            assert!(process_has_stopped(&dir.path().join("server")));
        }

        #[test]
        fn server_on_a_public_address_is_stopped() {
            let dir = tempfile::tempdir().unwrap();
            let error = start_fake_t3(
                "echo $$ > server; \
                 echo 'Pairing URL: http://192.0.2.10:3773/pair#token=SECRET'; exec sleep 60",
                dir.path(),
                Duration::from_secs(10),
            )
            .err()
            .unwrap();
            assert!(error.to_string().contains("loopback"), "{error:#}");
            assert!(process_has_stopped(&dir.path().join("server")));
        }
    }

    /// Needs an installed `t3` command. Run with `cargo test -- --ignored`.
    #[test]
    #[ignore = "starts the installed T3 Code CLI"]
    fn installed_t3_command_starts_and_stops() {
        let dir = tempfile::tempdir().unwrap();
        let program = find_t3_command(t3_command_dirs()).unwrap();
        let server = start_t3_command(
            program.as_os_str(),
            &t3_serve_args(dir.path()),
            dir.path(),
            READY_TIMEOUT,
        )
        .unwrap();
        let url = Url::parse(server.url()).unwrap();
        let address = (url.host_str().unwrap().to_owned(), url.port().unwrap());
        std::net::TcpStream::connect(&address).unwrap();
        drop(server);
        std::net::TcpStream::connect(&address).unwrap_err();
    }
}
