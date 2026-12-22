mod control;

use std::{
    env,
    fs::{self, File},
    io::{ErrorKind, IsTerminal, Read},
    os::unix::{fs::OpenOptionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use rustix::{
    event::{PollFd, PollFlags, poll},
    io::Errno,
    process::{self, Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal},
};

use crate::{
    cli::Recording,
    hud::{Hud, Target},
    output, session,
};
use control::Control;
pub use control::{hide_for_snapshot, status};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn interrupt(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::Relaxed);
}

enum Source {
    Region(Target),
    Output(String),
}

pub fn toggle(mode: Recording) -> Result<()> {
    let result = run(mode);
    let message = match &result {
        Ok(None) => return Ok(()),
        Ok(Some(path)) => format!("录屏已保存到 {}", path.display()),
        Err(e) => format!("录屏失败：{e:#}"),
    };
    let _ = Command::new("notify-send")
        .args(["-a", "Woom", "Woom", &message])
        .status();
    result.map(drop)
}

fn run(mode: Recording) -> Result<Option<PathBuf>> {
    let Some(_lock) = control::acquire()? else {
        return Ok(None);
    };
    let source = match mode {
        Recording::Region => match session::pick_recording()? {
            Some(target) => Source::Region(target),
            None => return Ok(None),
        },
        Recording::Full => Source::Output(output::cursor_output_name()?),
    };
    let mut control = Control::bind()?;
    record(source, &mut control).map(Some)
}

fn output_file(dir: &Path, timestamp: &str) -> Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let mut path = dir.join(format!("{timestamp}.mp4"));
    let mut suffix = 1;
    loop {
        match File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                path = dir.join(format!("{timestamp}-{suffix}.mp4"));
                suffix += 1;
            }
            Err(e) => return Err(e.into()),
        }
    }
}

fn record(source: Source, control: &mut Control) -> Result<PathBuf> {
    let home = PathBuf::from(env::var_os("HOME").context("missing HOME")?);
    ensure!(home.is_absolute(), "invalid HOME");
    let date = Command::new("date").arg("+%Y-%m-%d_%H-%M-%S").output()?;
    ensure!(date.status.success(), "date failed");
    let path = output_file(
        &home.join("Videos/woom"),
        std::str::from_utf8(&date.stdout)?.trim(),
    )?;
    let result = capture(source, control, &path);
    let metadata = path.metadata();
    if metadata.as_ref().is_ok_and(|m| m.len() == 0) {
        let _ = fs::remove_file(&path);
    }
    result?;
    ensure!(metadata?.len() > 0, "wl-screenrec produced no video");
    if std::io::stderr().is_terminal() {
        eprintln!("Saved  {}", path.display());
    }
    Ok(path)
}

fn capture(source: Source, control: &mut Control, path: &Path) -> Result<()> {
    let mut cmd = Command::new("wl-screenrec");
    let hud = match source {
        Source::Output(name) => {
            cmd.arg(format!("--output={name}"));
            None
        }
        Source::Region(target) => {
            let area = target.region;
            cmd.arg(format!(
                "--geometry={},{} {}x{}",
                area.x(),
                area.y(),
                area.width(),
                area.height()
            ));
            Hud::new(target).unwrap_or_else(|e| {
                eprintln!("Woom: recording HUD unavailable: {e:#}");
                None
            })
        }
    };
    // SAFETY: this single-purpose process only changes SIGINT for the recording
    // lifetime. The handler performs a single lock-free atomic store.
    if unsafe { libc::signal(libc::SIGINT, interrupt as *const () as libc::sighandler_t) }
        == libc::SIG_ERR
    {
        return Err(std::io::Error::last_os_error().into());
    }
    // Let wl-screenrec negotiate the backend. Hyprland's wlr path can offer only AR24.
    cmd.args(["--max-fps", "60", "-f"])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .process_group(0); // Only the owner forwards terminal interrupts.

    // Stop the recorder even if Woom is killed before it can send SIGINT.
    let owner = process::getpid();
    // SAFETY: only direct syscalls and allocation-free error handling before exec.
    unsafe {
        cmd.pre_exec(move || {
            process::set_parent_process_death_signal(Some(Signal::INT))?;
            if process::getppid() != Some(owner) {
                return Err(ErrorKind::Interrupted.into());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn().context("cannot start wl-screenrec")?;
    // Drain diagnostics continuously, keeping only the tail for actual errors.
    let mut stderr = child.stderr.take().unwrap();
    let log = std::thread::spawn(move || {
        let mut tail = Vec::new();
        let mut chunk = [0; 2048];
        while let Ok(n) = stderr.read(&mut chunk) {
            if n == 0 {
                break;
            }
            tail.extend_from_slice(&chunk[..n]);
            tail.drain(..tail.len().saturating_sub(4096));
        }
        String::from_utf8_lossy(&tail).trim().to_owned()
    });
    let mut progress = Progress {
        hud,
        started: None,
        saving: false,
    };
    let stop = wait_for_stop(control, &child, path, &mut progress);
    if stop.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let log = log.join().unwrap_or_default();
    stop?;
    if !status.success() {
        let detail = if log.is_empty() {
            status.to_string()
        } else {
            log
        };
        anyhow::bail!("wl-screenrec: {detail}");
    }
    Ok(())
}

struct Progress {
    hud: Option<Hud>,
    started: Option<Instant>,
    saving: bool,
}

impl Progress {
    fn seconds(&self) -> u64 {
        self.started.map_or(0, |t| t.elapsed().as_secs())
    }

    fn json(&self) -> String {
        if self.saving {
            r#"{"state":"saving"}"#.into()
        } else if self.started.is_some() {
            format!(r#"{{"state":"recording","elapsed":{}}}"#, self.seconds())
        } else {
            r#"{"state":"starting"}"#.into()
        }
    }

    fn display(&mut self, seconds: Option<u64>) {
        if let Some(hud) = &mut self.hud
            && let Err(e) = hud.update(seconds)
        {
            eprintln!("Woom: recording HUD disabled: {e:#}");
            self.hud = None;
        }
    }
}

fn wait_for_stop(
    control: &mut Control,
    child: &Child,
    path: &Path,
    progress: &mut Progress,
) -> Result<()> {
    let pid = pidfd_open(Pid::from_child(child), PidfdFlags::empty())?;
    loop {
        // The MP4 header confirms that the encoder opened the output successfully.
        if !progress.saving && progress.started.is_none() && path.metadata()?.len() > 0 {
            progress.started = Some(Instant::now());
        }
        if !progress.saving && control.snapshots.is_empty() && progress.started.is_some() {
            progress.display(Some(progress.seconds()));
        }
        let interval = match progress.started {
            None if !progress.saving => Duration::from_millis(80),
            Some(t) if !progress.saving => {
                Duration::from_millis(1000 - (t.elapsed().as_millis() % 1000) as u64)
            }
            _ => Duration::from_secs(1),
        };
        let mut fds = vec![
            PollFd::new(&control.listener, PollFlags::IN),
            PollFd::new(&pid, PollFlags::IN),
        ];
        fds.extend(
            control
                .snapshots
                .iter()
                .map(|s| PollFd::new(s, PollFlags::IN)),
        );
        match poll(&mut fds, Some(&interval.try_into()?)) {
            Err(Errno::INTR) => (),
            Err(e) => return Err(e.into()),
            Ok(_) => (),
        }
        if !fds[1].revents().is_empty() {
            return Ok(());
        }
        let request = fds[0].revents().contains(PollFlags::IN);
        let mut leases = fds[2..]
            .iter()
            .map(|fd| fd.revents().is_empty())
            .collect::<Vec<_>>()
            .into_iter();
        drop(fds);
        control.snapshots.retain(|_| leases.next().unwrap());
        let stop = request && control.handle(progress)?;
        if !progress.saving && (stop || INTERRUPTED.load(Ordering::Relaxed)) {
            progress.saving = true;
            progress.display(None);
            pidfd_send_signal(&pid, Signal::INT)?;
        }
    }
}

#[test]
fn same_second_recordings_preserve_previous_files() {
    let dir = env::temp_dir().join(format!("woom-record-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let first = output_file(&dir, "2026-12-22_12-00-00").unwrap();
    fs::write(&first, b"first").unwrap();
    let second = output_file(&dir, "2026-12-22_12-00-00").unwrap();
    assert_eq!(second, dir.join("2026-12-22_12-00-00-1.mp4"));
    assert_eq!(fs::read(first).unwrap(), b"first");
    fs::remove_dir_all(dir).unwrap();
}
