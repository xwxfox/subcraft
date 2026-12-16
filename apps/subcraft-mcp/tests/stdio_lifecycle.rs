//! Process-level shutdown checks: the binary must exit on EOF and on a closed stdout, and on
//! Linux it must die with its parent even while stdin is still open.

use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_subcraft-mcp")
}

fn wait_exit(child: &mut Child, limit: Duration) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            return Some(status);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn stdin_eof_exits_cleanly() {
    let mut child = Command::new(bin())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn subcraft-mcp");
    let mut stdin = child.stdin.take().expect("stdin pipe");
    stdin
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n")
        .expect("write ping");
    drop(stdin);
    let status = wait_exit(&mut child, Duration::from_secs(10)).expect("server did not exit after stdin EOF");
    assert!(status.success(), "clean exit after EOF: {status:?}");
}

#[test]
fn closed_stdout_exits_cleanly_before_stdin_eof() {
    let mut child = Command::new(bin())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn subcraft-mcp");
    // Closing the read end makes the server's next write fail with BrokenPipe, with stdin still open.
    drop(child.stdout.take());
    let mut stdin = child.stdin.take().expect("stdin pipe");
    stdin
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n")
        .expect("write ping");
    let status = wait_exit(&mut child, Duration::from_secs(10)).expect("server did not exit on broken stdout");
    assert!(status.success(), "clean exit on broken pipe: {status:?}");
    // Keep the stdin write end open until after the server has exited.
    drop(stdin);
}

#[cfg(target_os = "linux")]
#[test]
fn parent_death_terminates_an_orphaned_server_with_open_stdin() {
    // A shell spawns the server in the background (inheriting our open stdin pipe) and exits,
    // so the server is reparented while its stdin is still open. PR_SET_PDEATHSIG must end it.
    let mut shell = Command::new("/bin/sh")
        .arg("-c")
        .arg(format!("{} >/dev/null 2>&1 & echo $!", bin()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn intermediate shell");
    let mut shell_stdout = shell.stdout.take().expect("shell stdout");
    let status = wait_exit(&mut shell, Duration::from_secs(5)).expect("shell did not exit");
    assert!(status.success());
    let mut pid_text = String::new();
    use std::io::Read;
    shell_stdout.read_to_string(&mut pid_text).expect("read pid");
    let pid: i32 = pid_text.trim().parse().expect("child pid");
    // Keep shell.stdin alive: it holds the write end of the pipe that is the server's stdin.
    let _stdin_held = shell.stdin.take();

    let deadline = Instant::now() + Duration::from_secs(5);
    let gone = loop {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok();
        match stat {
            None => break true,
            // A zombie has exited (its resources are gone) and is only waiting to be reaped.
            Some(s) => if s.rsplit(')').next().is_some_and(|tail| tail.trim_start().starts_with('Z')) { break true; },
        }
        if Instant::now() >= deadline {
            break false;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    if !gone {
        let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
    }
    assert!(gone, "orphaned subcraft-mcp (pid {pid}) still running with its parent gone");
}
