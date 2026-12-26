mod actions;
mod control;
pub(crate) mod output;

use std::{
    fs,
    io::{ErrorKind, IsTerminal, Read},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::OnceLock,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use rustix::{
    event::{EventfdFlags, PollFd, PollFlags, eventfd, poll},
    fd::OwnedFd,
    io::Errno,
    process::{self, Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal},
};

use crate::{
    cli::{Recording, display_path, plain_text},
    config::{Codec, RecordingConfig},
    hud::{Hud, Target},
    output::cursor_output_name,
    session,
};
use control::Control;
pub use control::{hide_for_snapshot, status};

// One recording per process. Keep the fd alive for the entire signal handler lifetime.
static INTERRUPT: OnceLock<OwnedFd> = OnceLock::new();

extern "C" fn interrupt(_: libc::c_int) {
    if let Some(fd) = INTERRUPT.get() {
        let _ = rustix::io::write(fd, &1u64.to_ne_bytes());
    }
}

enum Source {
    Region(Target),
    Output(String),
}

struct Saved {
    path: PathBuf,
    config: RecordingConfig,
}

fn notify(message: &str) {
    let _ = Command::new("notify-send")
        .args(["-a", "Woom", "Woom", message])
        .status();
}

pub fn toggle(mode: Recording) -> Result<()> {
    let result = run(mode);
    match &result {
        Ok(None) => return Ok(()),
        Ok(Some(saved)) => {
            if let Err(e) = actions::after_save(&saved.path, &saved.config) {
                eprintln!("Woom: recording saved, post-save actions unavailable: {e}");
            }
        }
        Err(e) => {
            let detail = format!("{e:#}");
            let first = detail.lines().next().unwrap_or(&detail);
            notify(&format!("录屏失败：{}", plain_text(first)));
        }
    }
    result.map(drop)
}

fn run(mode: Recording) -> Result<Option<Saved>> {
    let Some(_lock) = control::acquire()? else {
        return Ok(None);
    };
    let config = RecordingConfig::load()?;
    let source = match mode {
        Recording::Region => match session::pick_recording()? {
            Some(target) => Source::Region(target),
            None => return Ok(None),
        },
        Recording::Full => Source::Output(cursor_output_name()?),
    };
    let mut control = Control::bind()?;
    let path = record(mode, source, &mut control, &config)?;
    Ok(Some(Saved { path, config }))
}

fn record(
    mode: Recording,
    source: Source,
    control: &mut Control,
    config: &RecordingConfig,
) -> Result<PathBuf> {
    let fd = eventfd(0, EventfdFlags::NONBLOCK | EventfdFlags::CLOEXEC)?;
    INTERRUPT.set(fd).expect("only one recording per process");
    // SAFETY: the handler only looks up an initialized fd and performs a nonblocking write.
    if unsafe { libc::signal(libc::SIGINT, interrupt as *const () as libc::sighandler_t) }
        == libc::SIG_ERR
    {
        return Err(std::io::Error::last_os_error().into());
    }
    let path = output::create(&config.directory, &config.filename, mode)?;
    let result = capture(source, control, &path, config);
    let metadata = path.metadata();
    if metadata.as_ref().is_ok_and(|m| m.len() == 0) {
        let _ = fs::remove_file(&path);
    }
    result?;
    ensure!(metadata?.len() > 0, "wl-screenrec produced no video");
    if std::io::stderr().is_terminal() {
        eprintln!("Saved  {}", display_path(&path));
    }
    Ok(path)
}

impl Codec {
    fn cli_value(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::H264 => Some("avc"),
            Self::Hevc => Some("hevc"),
            Self::Av1 => Some("av1"),
        }
    }
}

impl RecordingConfig {
    fn backend_args(&self) -> Vec<String> {
        let mut args = vec![
            "--max-fps".into(),
            self.max_fps.to_string(),
            "--bitrate".into(),
            format!("{}B", u64::from(self.bitrate_mbps) * 125_000),
        ];
        if let Some(codec) = self.codec.cli_value() {
            args.push("--codec".into());
            args.push(codec.into());
        }
        if !self.capture_cursor {
            args.push("--no-cursor".into());
        }
        args
    }
}

fn capture(
    source: Source,
    control: &mut Control,
    path: &Path,
    config: &RecordingConfig,
) -> Result<()> {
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
            Hud::new(target, config.hud).unwrap_or_else(|e| {
                eprintln!("Woom: recording HUD unavailable: {e:#}");
                None
            })
        }
    };
    // Let wl-screenrec negotiate the capture backend. Hyprland's wlr path can offer only AR24.
    cmd.args(config.backend_args())
        .arg("-f")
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
        if log.lines().count() > 1 {
            for line in log.lines() {
                eprintln!("{}", plain_text(line));
            }
        }
        let reason = backend_failure(&log)
            .map(str::to_owned)
            .unwrap_or_else(|| status.to_string());
        anyhow::bail!("wl-screenrec: {}", plain_text(&reason));
    }
    Ok(())
}

fn backend_failure(log: &str) -> Option<&str> {
    let mut lines = log.lines().rev().map(str::trim).filter(|s| !s.is_empty());
    lines
        .clone()
        .find(|s| {
            let line = s.to_ascii_lowercase();
            ["error", "failed", "fatal", "cannot"]
                .iter()
                .any(|word| line.contains(word))
        })
        .or_else(|| lines.next())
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

    fn needs_timer_tick(&self) -> bool {
        self.hud.as_ref().is_some_and(Hud::has_clock)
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
    let interrupt = INTERRUPT.get().expect("SIGINT handler installed");
    loop {
        // The MP4 header confirms that the encoder opened the output successfully.
        if !progress.saving && progress.started.is_none() && path.metadata()?.len() > 0 {
            progress.started = Some(Instant::now());
        }
        if !progress.saving && control.snapshots.is_empty() && progress.started.is_some() {
            progress.display(Some(progress.seconds()));
        }
        let interval = match progress.started {
            None if !progress.saving => Some(Duration::from_millis(80)),
            Some(t) if !progress.saving && progress.needs_timer_tick() => Some(
                Duration::from_millis(1000 - (t.elapsed().as_millis() % 1000) as u64),
            ),
            _ => None,
        };
        let timeout = interval.map(TryInto::try_into).transpose()?;
        let mut fds = vec![
            PollFd::new(&control.listener, PollFlags::IN),
            PollFd::new(&pid, PollFlags::IN),
            PollFd::new(
                interrupt,
                if progress.saving {
                    PollFlags::empty()
                } else {
                    PollFlags::IN
                },
            ),
        ];
        fds.extend(
            control
                .snapshots
                .iter()
                .map(|s| PollFd::new(s, PollFlags::IN)),
        );
        match poll(&mut fds, timeout.as_ref()) {
            Err(Errno::INTR) => continue,
            Err(e) => return Err(e.into()),
            Ok(_) => (),
        }
        if !fds[1].revents().is_empty() {
            return Ok(());
        }
        let request = fds[0].revents().contains(PollFlags::IN);
        let interrupted = fds[2].revents().contains(PollFlags::IN);
        let mut leases = fds[3..]
            .iter()
            .map(|fd| fd.revents().is_empty())
            .collect::<Vec<_>>()
            .into_iter();
        drop(fds);
        control.snapshots.retain(|_| leases.next().unwrap());
        let stop = request && control.handle(progress)?;
        if !progress.saving && (stop || interrupted) {
            progress.saving = true;
            progress.display(None);
            pidfd_send_signal(&pid, Signal::INT)?;
        }
    }
}

#[test]
fn backend_args_cover_all_options() {
    let cfg = RecordingConfig::parse(
        r#"
[recording]
directory = "/tmp/my videos"
filename = "Woom-{mode}-{date}_{time}"
max_fps = 240
codec = "h264"
bitrate_mbps = 20
capture_cursor = false
notify_on_save = false

[recording.hud]
timer = false
corners = true
"#,
    )
    .unwrap();
    assert_eq!(
        cfg.backend_args(),
        vec![
            "--max-fps",
            "240",
            "--bitrate",
            "2500000B",
            "--codec",
            "avc",
            "--no-cursor",
        ]
    );
    let home_cfg = RecordingConfig::default();
    assert_eq!(
        home_cfg.backend_args(),
        vec!["--max-fps", "60", "--bitrate", "5000000B"]
    );

    for (codec, expected) in [
        ("auto", None),
        ("h264", Some("avc")),
        ("hevc", Some("hevc")),
        ("av1", Some("av1")),
    ] {
        let parsed = RecordingConfig::parse(&format!("[recording]\ncodec = '{codec}'\n")).unwrap();
        assert_eq!(parsed.codec.cli_value(), expected);
    }
}

#[test]
fn interrupt_before_poll_remains_pending() {
    let fd = eventfd(0, EventfdFlags::NONBLOCK | EventfdFlags::CLOEXEC).unwrap();
    INTERRUPT.set(fd).unwrap();
    interrupt(libc::SIGINT);
    let mut fds = [PollFd::new(INTERRUPT.get().unwrap(), PollFlags::IN)];
    assert_eq!(poll(&mut fds, Some(&Default::default())).unwrap(), 1);
    assert!(fds[0].revents().contains(PollFlags::IN));
}

#[test]
fn backend_diagnostics_prefer_the_failure_over_warnings_and_progress() {
    assert_eq!(
        backend_failure("warning: fallback\nERROR: bad encoder\n0 fps"),
        Some("ERROR: bad encoder")
    );
    assert_eq!(
        backend_failure("startup\ninvalid device\n"),
        Some("invalid device")
    );
    assert_eq!(backend_failure(" \n"), None);
}
