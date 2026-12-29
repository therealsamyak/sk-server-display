//! Reads and changes T3 Code threads through the official `t3` CLI.
//!
//! Every call needs the server from [`crate::t3_server`] and blocks until the
//! CLI exits, so run it on a background thread. Errors never include the CLI
//! output, because its stack traces and server replies are not made for users.

use std::{
    ffi::{OsStr, OsString},
    io::{Read, Write as _},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

use anyhow::{Context as _, bail, ensure};
use serde::{Deserialize, de::DeserializeOwned};

/// The CLI gives up on most server requests after 30 seconds.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
/// Time for the CLI to end its session and unmount its app image.
#[cfg(unix)]
const STOP_GRACE: Duration = Duration::from_secs(3);
/// Wait for the output of a CLI that has exited.
const OUTPUT_GRACE: Duration = Duration::from_secs(2);
const SHOWN_MESSAGES: &str = "100";

const PROJECT_EXISTS: &str = "An active project already exists for";
const PROJECT_NOT_FOUND: &str = "No T3 Code project matches";

/// CLI error text, and what to tell the user instead.
const KNOWN_FAILURES: [(&str, &str); 10] = [
    (
        "No running T3 Code server uses",
        "the T3 Code server is not running",
    ),
    (
        "Could not reach the T3 Code server",
        "could not reach the T3 Code server",
    ),
    (
        "refused the connection",
        "could not reach the T3 Code server",
    ),
    (
        "did not reply",
        "the T3 Code server did not reply, so the change may have been made. Refresh before you try again",
    ),
    (
        "the project has no default model",
        "no coding agent is ready. Install one that T3 Code supports, such as Codex or Claude Code, and sign in to it",
    ),
    (
        "is no longer available",
        "this T3 Code thread no longer exists",
    ),
    (
        "The thread was not found",
        "this T3 Code thread no longer exists",
    ),
    (
        "Workspace root does not exist",
        "the project folder does not exist",
    ),
    (
        "Workspace root is not a directory",
        "the project path is not a folder",
    ),
    (
        PROJECT_NOT_FOUND,
        "T3 Code does not have this project folder",
    ),
];

/// A T3 Code thread in the thread list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thread {
    pub id: String,
    pub title: String,
    /// `settled`, `waiting` for an answer, or the state of the latest run,
    /// such as `idle`, `running`, `completed` or `failed`.
    pub status: String,
}

/// A message in a T3 Code thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// `user`, `assistant`, `system`, or `error` for why the latest run failed.
    pub role: String,
    pub text: String,
}

/// Lists the threads of the project in this absolute folder, newest first.
///
/// A folder that T3 Code does not know yet has no threads. A folder inside a
/// known project lists the threads of that project.
pub fn list(project: &str) -> anyhow::Result<Vec<Thread>> {
    T3Cli::installed()?.list_threads(project)
}

/// Returns the latest 100 messages of a thread, oldest first.
pub fn show(id: &str) -> anyhow::Result<Conversation> {
    T3Cli::installed()?.show_thread(id)
}

/// Starts a thread in this absolute project folder and returns the thread ID.
///
/// Adds the folder as a T3 Code project first when needed. Does not wait for
/// the agent to answer.
pub fn start(project: &str, text: &str, provider: &str, model: &str) -> anyhow::Result<String> {
    T3Cli::installed()?.start_thread(project, text, provider, model)
}

/// Sends a message to a thread. A busy thread gets it as its next turn.
pub fn send(id: &str, text: &str) -> anyhow::Result<()> {
    T3Cli::installed()?.send_message(id, text)
}

/// Settles a thread. A new message makes it active again.
pub fn settle(id: &str) -> anyhow::Result<()> {
    T3Cli::installed()?.settle_thread(id)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedThread {
    thread_id: String,
    title: String,
    status: String,
    settled: bool,
    #[serde(default)]
    waiting_for_input: bool,
}

#[derive(Deserialize)]
struct ShownThread {
    thread: ThreadDetails,
    messages: Vec<ShownMessage>,
    error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadDetails {
    status: String,
    model: Option<String>,
    branch: Option<String>,
    #[serde(default)]
    settled: bool,
    #[serde(default)]
    pending_request_count: usize,
}

pub struct Conversation {
    pub messages: Vec<Message>,
    pub status: String,
    pub model: Option<String>,
    pub branch: Option<String>,
}

#[derive(Deserialize)]
struct ShownMessage {
    role: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartedThread {
    thread_id: String,
}

struct T3Cli {
    program: PathBuf,
    data_dir: PathBuf,
    timeout: Duration,
}

impl T3Cli {
    fn installed() -> anyhow::Result<Self> {
        Ok(Self {
            program: crate::t3_server::program()?,
            data_dir: crate::t3_server::data_dir()?,
            timeout: COMMAND_TIMEOUT,
        })
    }

    fn list_threads(&self, project: &str) -> anyhow::Result<Vec<Thread>> {
        check_project_path(project)?;
        let output = self.run(["thread", "list"], ["--json", "--project", project], None)?;
        if output.failed_with(PROJECT_NOT_FOUND) {
            return Ok(Vec::new());
        }
        let threads: Vec<ListedThread> = output.json()?;
        Ok(threads
            .into_iter()
            .map(|thread| Thread {
                id: thread.thread_id,
                title: thread.title,
                status: if thread.settled {
                    "settled".to_owned()
                } else if thread.waiting_for_input {
                    "waiting".to_owned()
                } else {
                    thread.status
                },
            })
            .collect())
    }

    fn show_thread(&self, id: &str) -> anyhow::Result<Conversation> {
        check_thread_id(id)?;
        let thread: ShownThread = self
            .run(
                ["thread", "show"],
                ["--json", "--messages", SHOWN_MESSAGES, id],
                None,
            )?
            .json()?;
        let error = thread.error.map(|text| Message {
            role: "error".to_owned(),
            text,
        });
        let messages = thread
            .messages
            .into_iter()
            .map(|message| Message {
                role: message.role,
                text: message.text,
            })
            .chain(error)
            .collect();
        let details = thread.thread;
        Ok(Conversation {
            messages,
            model: details.model,
            branch: details.branch,
            status: if details.settled {
                "settled".into()
            } else if details.pending_request_count > 0 {
                "waiting".into()
            } else {
                details.status
            },
        })
    }

    fn start_thread(
        &self,
        project: &str,
        text: &str,
        provider: &str,
        model: &str,
    ) -> anyhow::Result<String> {
        let provider = provider.trim();
        let model = model.trim();
        ensure!(
            provider.is_empty() == model.is_empty(),
            "Enter both provider and model, or leave both blank for the project default."
        );
        ensure!(
            !provider.starts_with('-') && !model.starts_with('-'),
            "Provider and model IDs cannot start with a dash."
        );
        check_project_path(project)?;
        check_message_text(text)?;
        let added = self.run(["project", "add"], [project], None)?;
        if !added.failed_with(PROJECT_EXISTS) {
            added.check()?;
        }
        let command = ["thread", "start"];
        let output = if provider.is_empty() {
            self.run(command, ["--json", project, "-"], Some(text))?
        } else {
            self.run(
                command,
                [
                    "--json",
                    "--provider",
                    provider,
                    "--model",
                    model,
                    project,
                    "-",
                ],
                Some(text),
            )?
        };
        let started: StartedThread = output.json()?;
        Ok(started.thread_id)
    }

    fn send_message(&self, id: &str, text: &str) -> anyhow::Result<()> {
        check_thread_id(id)?;
        check_message_text(text)?;
        self.run(["thread", "send"], ["--json", id, "-"], Some(text))?
            .check()
    }

    fn settle_thread(&self, id: &str) -> anyhow::Result<()> {
        check_thread_id(id)?;
        self.run(["thread", "settle"], ["--json", id], None)?
            .check()
    }

    /// Runs one CLI command. `input` goes through standard input, because other
    /// users can read command arguments and their length is limited.
    fn run<const N: usize>(
        &self,
        command: [&str; 2],
        args: [&str; N],
        input: Option<&str>,
    ) -> anyhow::Result<CliOutput> {
        let mut all_args: Vec<OsString> = command.map(OsString::from).into();
        all_args.extend(["--base-dir".into(), self.data_dir.clone().into()]);
        all_args.extend(args.map(OsString::from));
        run_t3_cli(
            self.program.as_os_str(),
            &all_args,
            &self.data_dir,
            input,
            self.timeout,
        )
    }
}

fn check_project_path(project: &str) -> anyhow::Result<()> {
    ensure!(
        Path::new(project).is_absolute(),
        "the project folder must be an absolute path"
    );
    Ok(())
}

/// Rejects text that the CLI would read as an option.
fn check_thread_id(id: &str) -> anyhow::Result<()> {
    ensure!(
        !id.is_empty()
            && !id.starts_with('-')
            && !id.contains(|c: char| c.is_whitespace() || c.is_control()),
        "invalid T3 Code thread ID"
    );
    Ok(())
}

fn check_message_text(text: &str) -> anyhow::Result<()> {
    ensure!(!text.trim().is_empty(), "the message is empty");
    Ok(())
}

/// This type has no `Debug` output because the CLI can print private data.
struct CliOutput {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: String,
}

impl CliOutput {
    fn failed_with(&self, text: &str) -> bool {
        !self.status.success() && self.stderr.contains(text)
    }

    fn check(&self) -> anyhow::Result<()> {
        if self.status.success() {
            return Ok(());
        }
        for (text, message) in KNOWN_FAILURES {
            if self.stderr.contains(text) {
                bail!(message);
            }
        }
        bail!("the T3 Code command failed ({})", self.status)
    }

    fn json<T: DeserializeOwned>(&self) -> anyhow::Result<T> {
        self.check()?;
        // The parser error can quote the reply, so drop it.
        serde_json::from_slice(&self.stdout)
            .ok()
            .context("T3 Code sent an unexpected reply. Update the `t3` command, then try again")
    }
}

fn run_t3_cli(
    program: &OsStr,
    args: &[OsString],
    current_dir: &Path,
    input: Option<&str>,
    timeout: Duration,
) -> anyhow::Result<CliOutput> {
    let mut command = Command::new(program);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // CREATE_NO_WINDOW: do not open a console window.
        command.creation_flags(0x0800_0000);
    }
    let mut child = command
        .args(args)
        .current_dir(current_dir)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("could not start the `t3` command")?;
    // Use other threads for the pipes, so a full pipe never blocks the CLI.
    if let (Some(mut stdin), Some(input)) = (child.stdin.take(), input) {
        let input = input.to_owned();
        std::thread::spawn(move || {
            // A CLI that fails early closes its input, and its status tells why.
            stdin.write_all(input.as_bytes()).ok();
        });
    }
    let stdout = child.stdout.take().map(read_pipe_to_end);
    let stderr = child.stderr.take().map(read_pipe_to_end);

    let deadline = Instant::now() + timeout;
    let Some(status) = wait_for_exit(&mut child, deadline)? else {
        stop_t3_cli(&mut child);
        bail!(
            "T3 Code did not finish in time, so the change may have been made. Refresh before you try again"
        );
    };
    let receive = |pipe: Option<Receiver<Vec<u8>>>| {
        pipe.and_then(|pipe| pipe.recv_timeout(OUTPUT_GRACE).ok())
            .unwrap_or_default()
    };
    Ok(CliOutput {
        status,
        stdout: receive(stdout),
        stderr: String::from_utf8_lossy(&receive(stderr)).into_owned(),
    })
}

fn read_pipe_to_end(mut pipe: impl Read + Send + 'static) -> Receiver<Vec<u8>> {
    let (sender, output) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.read_to_end(&mut bytes).ok();
        // The caller stops listening after the deadline.
        sender.send(bytes).ok();
    });
    output
}

fn wait_for_exit(child: &mut Child, deadline: Instant) -> anyhow::Result<Option<ExitStatus>> {
    loop {
        let status = child
            .try_wait()
            .context("could not wait for the `t3` command")?;
        if status.is_some() || Instant::now() >= deadline {
            return Ok(status);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Asks the CLI to stop, so it can unmount its app image, then kills it.
fn stop_t3_cli(child: &mut Child) {
    #[cfg(unix)]
    {
        use rustix::process::{Pid, Signal, kill_process_group};
        let group = Pid::from_child(child);
        kill_process_group(group, Signal::TERM).ok();
        wait_for_exit(child, Instant::now() + STOP_GRACE).ok();
        kill_process_group(group, Signal::KILL).ok();
    }
    #[cfg(windows)]
    child.kill().ok();
    child.wait().ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_arguments_are_rejected() {
        check_project_path("relative/project").unwrap_err();
        for id in ["", "-", "--help", "a b", "a\n"] {
            check_thread_id(id).unwrap_err();
        }
        check_thread_id("mcp:1eb85057-0777-4578-a96b-93032ecd8681").unwrap();
        check_message_text(" \n").unwrap_err();
    }

    #[cfg(unix)]
    mod commands {
        use super::*;

        /// Runs a shell script in place of the T3 Code CLI.
        fn fake_t3(dir: &tempfile::TempDir, script: &str) -> T3Cli {
            use std::os::unix::fs::PermissionsExt as _;
            let program = dir.path().join("t3");
            // Write under another name first: a program that is open for
            // writing cannot start.
            let draft = dir.path().join("t3-draft");
            std::fs::write(&draft, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&draft, std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::rename(&draft, &program).unwrap();
            T3Cli {
                program,
                data_dir: dir.path().into(),
                timeout: Duration::from_secs(10),
            }
        }

        fn read(dir: &tempfile::TempDir, name: &str) -> String {
            std::fs::read_to_string(dir.path().join(name)).unwrap()
        }

        #[test]
        fn thread_list_shows_settled_and_waiting_threads() {
            let dir = tempfile::tempdir().unwrap();
            let t3 = fake_t3(
                &dir,
                r#"printf '%s\n' "$@" > args
cat <<'JSON'
[{"threadId":"a","title":"One","status":"running","settled":false,"model":"m"},
 {"threadId":"b","title":"Two","status":"running","settled":false,"waitingForInput":true},
 {"threadId":"c","title":"Three","status":"failed","settled":true,"waitingForInput":false}]
JSON"#,
            );
            let threads = t3.list_threads("/work/project").unwrap();
            let summary: Vec<_> = threads
                .iter()
                .map(|thread| (&*thread.id, &*thread.title, &*thread.status))
                .collect();
            assert_eq!(
                summary,
                [
                    ("a", "One", "running"),
                    ("b", "Two", "waiting"),
                    ("c", "Three", "settled")
                ]
            );
            assert_eq!(
                read(&dir, "args"),
                format!(
                    "thread\nlist\n--base-dir\n{}\n--json\n--project\n/work/project\n",
                    dir.path().display()
                )
            );
        }

        #[test]
        fn unknown_project_has_no_threads() {
            let dir = tempfile::tempdir().unwrap();
            let t3 = fake_t3(
                &dir,
                "echo \"No T3 Code project matches '/work'.\" >&2; exit 1",
            );
            assert_eq!(t3.list_threads("/work").unwrap(), []);
        }

        #[test]
        fn shown_thread_ends_with_its_run_error() {
            let dir = tempfile::tempdir().unwrap();
            let t3 = fake_t3(
                &dir,
                r#"echo '{"thread":{"status":"failed","model":"example"},"messages":[{"role":"user","text":"Hi","runId":null}],"error":"No agent"}'"#,
            );
            let conversation = t3.show_thread("a").unwrap();
            assert_eq!(conversation.status, "failed");
            assert_eq!(conversation.model.as_deref(), Some("example"));
            let messages = conversation.messages;
            let summary: Vec<_> = messages
                .iter()
                .map(|message| (&*message.role, &*message.text))
                .collect();
            assert_eq!(summary, [("user", "Hi"), ("error", "No agent")]);
        }

        #[test]
        fn started_thread_reuses_its_project_and_reads_the_message_from_input() {
            let dir = tempfile::tempdir().unwrap();
            let t3 = fake_t3(
                &dir,
                r#"echo "$*" >> args
if [ "$1" = project ]; then
  echo "ERROR: An active project already exists for '/work'." >&2; exit 1
fi
cat > message
echo '{"threadId":"mcp:1","projectId":"p","runId":null}'"#,
            );
            // Larger than a pipe, and it starts like an option.
            let text = format!("--help \"é\"\n{}", "x".repeat(200_000));
            assert_eq!(t3.start_thread("/work", &text, "", "").unwrap(), "mcp:1");
            assert_eq!(read(&dir, "message"), text);
            let args = read(&dir, "args");
            assert_eq!(args.lines().count(), 2, "{args}");
            assert!(args.ends_with("--json /work -\n"), "{args}");
        }

        #[test]
        fn new_thread_can_override_the_project_model() {
            let dir = tempfile::tempdir().unwrap();
            let t3 = fake_t3(
                &dir,
                r#"echo "$*" >> args
cat >/dev/null
echo '{"threadId":"example"}'"#,
            );
            assert!(t3.start_thread("/work", "Hi", "provider", "").is_err());
            assert!(!dir.path().join("args").exists());
            t3.start_thread("/work", "Hi", "provider", "model").unwrap();
            assert!(read(&dir, "args").ends_with("--provider provider --model model /work -\n"));
        }

        #[test]
        fn thread_does_not_start_when_the_project_cannot_be_added() {
            let dir = tempfile::tempdir().unwrap();
            let t3 = fake_t3(
                &dir,
                "echo \"$1\" >> args; echo 'Workspace root does not exist: /work' >&2; exit 1",
            );
            let error = t3.start_thread("/work", "Hi", "", "").unwrap_err();
            assert_eq!(error.to_string(), "the project folder does not exist");
            assert_eq!(read(&dir, "args"), "project\n");
        }

        #[test]
        fn errors_never_include_the_cli_output() {
            let dir = tempfile::tempdir().unwrap();
            for script in [
                "echo SECRET; echo 'Bearer SECRET' >&2; exit 3",
                "echo 'Could not reach the T3 Code server at SECRET' >&2; exit 1",
                "echo '[{\"threadId\":\"SECRET\",\"settled\":\"SECRET\"}]'",
            ] {
                let error = fake_t3(&dir, script).list_threads("/work").unwrap_err();
                let error = format!("{error:#} {error:?}");
                assert!(!error.contains("SECRET"), "{error}");
            }
        }

        #[test]
        fn cli_that_never_finishes_is_stopped() {
            let dir = tempfile::tempdir().unwrap();
            let mut t3 = fake_t3(
                &dir,
                "trap 'echo stopped > stopped; exit 0' TERM; while :; do sleep 0.05; done",
            );
            t3.timeout = Duration::from_millis(500);
            let error = t3.settle_thread("a").unwrap_err();
            assert!(error.to_string().contains("did not finish"), "{error:#}");
            assert_eq!(read(&dir, "stopped"), "stopped\n");
        }
    }
}
