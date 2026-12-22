use super::Progress;
use anyhow::{Context, Result, ensure};
use std::{
    env,
    fs::{self, File, TryLockError},
    io::{ErrorKind, Read, Write},
    os::unix::{
        fs::FileTypeExt,
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    thread,
    time::Duration,
};

fn runtime() -> Result<PathBuf> {
    let dir = PathBuf::from(env::var_os("XDG_RUNTIME_DIR").context("missing XDG_RUNTIME_DIR")?);
    ensure!(dir.is_absolute(), "invalid XDG_RUNTIME_DIR");
    let display = env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    Ok(dir.join(format!("woom-record-{}.sock", display.replace('/', "_"))))
}

fn request(command: u8) -> Result<Option<UnixStream>> {
    let mut client = match UnixStream::connect(runtime()?) {
        Ok(stream) => stream,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
            return Ok(None);
        }
        Err(e) => return Err(e.into()),
    };
    client.set_read_timeout(Some(Duration::from_secs(2)))?;
    client.write_all(&[command])?;
    Ok(Some(client))
}

fn has_owner(lock: &File) -> Result<bool> {
    match lock.try_lock_shared() {
        Ok(()) => {
            lock.unlock()?;
            Ok(false)
        }
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

// A status probe can briefly block the exclusive lock without owning a recording.
fn claim(lock: &File) -> Result<bool> {
    for _ in 0..100 {
        match lock.try_lock() {
            Ok(()) => return Ok(true),
            Err(TryLockError::WouldBlock) if has_owner(lock)? => return Ok(false),
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(1)),
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
    }
    anyhow::bail!("recording state remained locked by a reader")
}

// The owner holds the lock from selection until the child has finalized the MP4.
pub(super) fn acquire() -> Result<Option<File>> {
    let socket = runtime()?;
    let lock = File::options()
        .create(true)
        .append(true)
        .open(socket.with_extension("lock"))?;
    if !claim(&lock)? {
        request(b'S')?;
        return Ok(None);
    }
    if socket
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_socket())
    {
        fs::remove_file(socket)?;
    }
    Ok(Some(lock))
}

fn active() -> Result<bool> {
    if env::var_os("XDG_RUNTIME_DIR").is_none() {
        return Ok(false);
    }
    let lock = match File::open(runtime()?.with_extension("lock")) {
        Ok(lock) => lock,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    has_owner(&lock)
}

#[test]
fn status_probe_does_not_consume_a_recording_toggle() {
    let path = env::temp_dir().join(format!("woom-lock-{}", std::process::id()));
    let owner = File::create_new(&path).unwrap();
    let reader = File::open(&path).unwrap();
    let other = File::open(&path).unwrap();
    fs::remove_file(path).unwrap();
    reader.lock_shared().unwrap();
    let probe = thread::spawn(move || {
        thread::sleep(Duration::from_millis(10));
        drop(reader);
    });
    assert!(claim(&owner).unwrap());
    assert!(!claim(&other).unwrap());
    probe.join().unwrap();
}

pub fn status() -> Result<()> {
    if !active()? {
        println!(r#"{{"state":"idle"}}"#);
    } else if let Some(mut stream) = request(b'?')? {
        let mut reply = String::new();
        stream.read_to_string(&mut reply)?;
        ensure!(!reply.is_empty(), "recording ended during status request");
        println!("{reply}");
    } else {
        println!(r#"{{"state":"selecting"}}"#);
    }
    Ok(())
}

// The connection stays open until the other Woom instance finishes its snapshot.
// Closing it (even on a crash) lets the owner restore the HUD.
pub fn hide_for_snapshot() -> Result<Option<UnixStream>> {
    if !active()? {
        return Ok(None);
    }
    let Some(mut guard) = request(b'H')? else {
        return Ok(None);
    };
    let mut ack = [0];
    guard
        .read_exact(&mut ack)
        .context("waiting for recording HUD to hide")?;
    ensure!(ack == [1], "failed to hide recording HUD");
    Ok(Some(guard))
}

pub(super) struct Control {
    pub listener: UnixListener,
    pub snapshots: Vec<UnixStream>,
}

impl Control {
    pub fn bind() -> Result<Self> {
        Ok(Self {
            listener: UnixListener::bind(runtime()?)?,
            snapshots: Vec::new(),
        })
    }

    pub fn handle(&mut self, progress: &mut Progress) -> Result<bool> {
        let (mut client, _) = self.listener.accept()?;
        client.set_read_timeout(Some(Duration::from_millis(100)))?;
        let mut command = [0];
        if client.read_exact(&mut command).is_err() {
            return Ok(false);
        }
        match command[0] {
            b'S' => return Ok(true),
            b'?' => {
                let _ = client.write_all(progress.json().as_bytes());
            }
            b'H' => {
                progress.display(None);
                if client.write_all(&[1]).is_ok() {
                    self.snapshots.push(client);
                }
            }
            _ => (),
        }
        Ok(false)
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        if let Ok(addr) = self.listener.local_addr()
            && let Some(path) = addr.as_pathname()
        {
            let _ = fs::remove_file(path);
        }
    }
}
