//! Sound playback: one player process at a time on a background thread,
//! bounded by a deadline; built-in tones are cached as WAV files first.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::tones::builtin_wav;
use gentle_core::notifications::player_error_line;

/// Gentle Shell's bounded playback deadline.
const PLAYBACK_TIMEOUT: Duration = Duration::from_millis(11_000);

/// One playback at a time, like Gentle Shell's shared playback reservation.
static PLAYING: AtomicBool = AtomicBool::new(false);

pub(super) fn play(sound: String) {
    let Some(_reservation) = reserve() else {
        return;
    };
    let _spawned = std::thread::Builder::new()
        .name("alert-sound".into())
        .spawn(move || {
            let _ = play_reserved(&sound, false);
            drop(_reservation);
        });
    // A failed spawn drops the closure and its reservation.
}

/// Test playback uses the same reservation, tone resolution and player as a
/// real alert, but returns the failure instead of swallowing it. The caller
/// runs this away from the UI thread.
pub(super) fn test(sound: String) -> Result<(), PlaybackError> {
    let _reservation = reserve().ok_or(PlaybackError::Busy)?;
    play_reserved(&sound, true)
}

struct Reservation;

fn reserve() -> Option<Reservation> {
    if PLAYING.swap(true, Ordering::AcqRel) {
        None
    } else {
        Some(Reservation)
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        PLAYING.store(false, Ordering::Release);
    }
}

fn play_reserved(sound: &str, capture_stderr: bool) -> Result<(), PlaybackError> {
    let path = match sound_path(sound) {
        Ok(path) => path,
        Err(SoundPathError::CacheUnavailable) => {
            return Err(PlaybackError::CacheUnavailable);
        }
        Err(SoundPathError::CacheWrite { dir, error }) => {
            return Err(PlaybackError::CacheWrite { dir, error });
        }
    };
    run_player(&path, capture_stderr)
}

#[derive(Debug)]
pub(super) enum SoundPathError {
    CacheUnavailable,
    CacheWrite {
        dir: std::path::PathBuf,
        error: String,
    },
}

/// The file to play: the user's, or the bundled tone written once to the cache.
fn sound_path(sound: &str) -> Result<std::path::PathBuf, SoundPathError> {
    if let Some(path) = sound.strip_prefix("file:") {
        return Ok(std::path::PathBuf::from(path));
    }
    let id = sound
        .strip_prefix("builtin:")
        .ok_or(SoundPathError::CacheUnavailable)?;
    let bytes = builtin_wav(id).ok_or(SoundPathError::CacheUnavailable)?;
    let dir = dirs::cache_dir()
        .ok_or(SoundPathError::CacheUnavailable)?
        .join("gentle-shell-gpui")
        .join("sounds");
    let path = dir.join(format!("{id}.wav"));
    let current = std::fs::metadata(&path).is_ok_and(|m| m.len() == bytes.len() as u64);
    if !current {
        let write = (|| {
            std::fs::create_dir_all(&dir)?;
            let temp = dir.join(format!("{id}.{}.tmp", std::process::id()));
            std::fs::write(&temp, &bytes)?;
            std::fs::rename(&temp, &path)
        })();
        if let Err(error) = write {
            return Err(SoundPathError::CacheWrite {
                dir,
                error: error.to_string(),
            });
        }
    }
    Ok(path)
}

/// Gentle Shell's players: `afplay` on macOS, the first of
/// `paplay`/`pw-play`/`aplay` on Linux (nothing found: silent), and on Windows
/// the fixed system PowerShell playing WAV through .NET `SoundPlayer`, hidden.
#[cfg(target_os = "macos")]
fn player_command(path: &Path) -> Option<std::process::Command> {
    let mut command = pi_rpc::command("/usr/bin/afplay");
    command.arg(path);
    Some(command)
}

#[cfg(target_os = "windows")]
fn player_command(path: &Path) -> Option<std::process::Command> {
    // Same trust anchor as Gentle Shell's adapter; the path travels in the
    // environment, so no byte of it becomes command text.
    let mut command =
        pi_rpc::command("C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe");
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            "(New-Object System.Media.SoundPlayer $env:GENTLE_ALERT_SOUND).PlaySync()",
        ])
        .env("GENTLE_ALERT_SOUND", path);
    Some(command)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn player_command(path: &Path) -> Option<std::process::Command> {
    let player = ["/usr/bin/paplay", "/usr/bin/pw-play", "/usr/bin/aplay"]
        .into_iter()
        .find(|p| Path::new(p).is_file())?;
    let mut command = pi_rpc::command(player);
    command.arg(path);
    Some(command)
}

#[derive(Debug)]
pub(super) enum PlaybackError {
    Busy,
    CacheUnavailable,
    CacheWrite { dir: PathBuf, error: String },
    NoPlayer,
    Start(String),
    Exit { code: Option<i32>, stderr: String },
    TimedOut,
    Wait(String),
}

fn run_player(path: &Path, capture_stderr: bool) -> Result<(), PlaybackError> {
    use std::process::Stdio;
    let Some(mut command) = player_command(path) else {
        return Err(PlaybackError::NoPlayer);
    };
    let mut child = match command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(if capture_stderr {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            return Err(PlaybackError::Start(format!(
                "{}: {error}",
                command.get_program().to_string_lossy()
            )));
        }
    };
    if !capture_stderr {
        // Real alerts keep the original silent player loop and deadline.
        let started = Instant::now();
        while let Ok(None) = child.try_wait() {
            if started.elapsed() >= PLAYBACK_TIMEOUT {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        return Ok(());
    }
    // Keep the actual spawn error rather than only the program name.
    let stderr = child
        .stderr
        .take()
        .ok_or(PlaybackError::Start("stderr pipe".into()))?;
    let started = Instant::now();
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = sender.send(bounded_stderr(stderr));
    });
    let mut wait_error = None;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(error) => {
                wait_error = Some(error.to_string());
                break None;
            }
        }
        if started.elapsed() >= PLAYBACK_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    // A descendant can inherit stderr and keep the pipe open after the player
    // exits. Never let that extend the playback deadline.
    let detail = receiver
        .recv_timeout(Duration::from_millis(100))
        .unwrap_or_default();
    if let Some(error) = wait_error {
        return Err(PlaybackError::Wait(error));
    }
    let Some(status) = status else {
        return Err(PlaybackError::TimedOut);
    };
    if status.success() {
        Ok(())
    } else {
        Err(PlaybackError::Exit {
            code: status.code(),
            stderr: detail,
        })
    }
}

/// Drain stderr (so a full pipe cannot stall playback) but keep only a small
/// prefix for the Test result.
fn bounded_stderr(mut stderr: impl Read) -> String {
    const LIMIT: usize = 4096;
    let mut kept = Vec::new();
    let mut buffer = [0; 1024];
    loop {
        let count = match stderr.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        let keep = count.min(LIMIT.saturating_sub(kept.len()));
        kept.extend_from_slice(&buffer[..keep]);
    }
    let decoded = decode_player_output(&kept);
    player_error_line(&decoded).to_string()
}

#[cfg(windows)]
fn decode_player_output(bytes: &[u8]) -> String {
    use windows::Win32::Globalization::{
        CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar,
    };

    let fallback = || {
        String::from_utf8_lossy(bytes)
            .chars()
            .filter(|c| !c.is_control() && *c != '\u{fffd}')
            .collect()
    };
    unsafe {
        let len = MultiByteToWideChar(CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, None);
        if len <= 0 {
            return fallback();
        }
        let mut wide = vec![0u16; len as usize];
        let written = MultiByteToWideChar(
            CP_OEMCP,
            MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0),
            bytes,
            Some(&mut wide),
        );
        if written <= 0 {
            return fallback();
        }
        String::from_utf16_lossy(&wide[..written as usize])
    }
}

#[cfg(not(windows))]
fn decode_player_output(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::bounded_stderr;

    #[test]
    fn stderr_keeps_the_first_line_and_drains_the_pipe() {
        let input = "error: ".repeat(2000);
        assert_eq!(bounded_stderr(input.as_bytes()), &input[..200]);
        assert_eq!(bounded_stderr(&b"\n \n first \nsecond"[..]), "first");
    }

    #[cfg(windows)]
    #[test]
    fn windows_output_decodes_the_console_oem_code_page() {
        use super::decode_player_output;
        use windows::Win32::Globalization::{CP_OEMCP, WideCharToMultiByte};

        let text = "Excepción al llamar a \"PlaySync\" - español";
        let wide: Vec<u16> = text.encode_utf16().collect();
        let len = unsafe { WideCharToMultiByte(CP_OEMCP, 0, &wide, None, None, None) };
        assert!(len > 0);
        let mut bytes = vec![0u8; len as usize];
        let written =
            unsafe { WideCharToMultiByte(CP_OEMCP, 0, &wide, Some(&mut bytes), None, None) };
        assert_eq!(written, len);
        assert_eq!(decode_player_output(&bytes), text);
    }
}
