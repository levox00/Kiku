//! One background thread owns both ends of a private child pipe. The UI only
//! reads the newest decoded frame. There is no render backlog or HTTP image URL.
use crate::bridge;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const SIDE: u32 = 448;
const IO_ERROR: &str =
    "The viewer service stopped responding. Check the installation and restart it.";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Mode {
    pub preview: bool,
    pub detail: bool,
    pub drive: bool,
}

enum Message {
    Mode(Mode),
    Action(&'static str),
    Stop,
}

pub(super) struct Update {
    pub state: Value,
    pub pixels: Option<(u32, Vec<u8>)>,
}

type Latest = Arc<Mutex<Option<Update>>>;

pub(super) struct Worker {
    tx: mpsc::Sender<Message>,
    latest: Latest,
    mode: Mode,
    job: Option<JoinHandle<Result<(), String>>>,
}

impl Worker {
    pub fn start(viewer: PathBuf, model: PathBuf, mode: Mode) -> Self {
        let (tx, rx) = mpsc::channel();
        let latest = Latest::default();
        let frames = latest.clone();
        let job = thread::spawn(move || run(&viewer, &model, mode, &rx, &frames));
        Self {
            tx,
            latest,
            mode,
            job: Some(job),
        }
    }
    pub fn set_mode(&mut self, mode: Mode) {
        if self.mode != mode {
            self.mode = mode;
            let _ = self.tx.send(Message::Mode(mode));
        }
    }
    pub fn action(&self, action: &'static str) {
        let _ = self.tx.send(Message::Action(action));
    }
    pub fn stop(&self) {
        let _ = self.tx.send(Message::Stop);
    }
    pub fn take(&self) -> Option<Update> {
        self.latest.lock().ok()?.take()
    }
    pub fn finished(&mut self) -> Option<Result<(), String>> {
        if !self.job.as_ref()?.is_finished() {
            return None;
        }
        Some(
            self.job
                .take()?
                .join()
                .unwrap_or_else(|_| Err(IO_ERROR.into())),
        )
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
        // On normal close let the viewer release the camera. EOF also closes
        // the private service if Studio exits during a slow initial build.
        let until = Instant::now() + Duration::from_millis(650);
        while self.job.as_ref().is_some_and(|j| !j.is_finished()) && Instant::now() < until {
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn read_update(input: &mut impl BufRead) -> Result<Update, String> {
    let bad = || IO_ERROR.to_owned();
    let mut line = Vec::new();
    input
        .take(8192)
        .read_until(b'\n', &mut line)
        .map_err(|_| bad())?;
    if line.last() != Some(&b'\n') {
        return Err(bad());
    }
    let state: Value = serde_json::from_slice(&line).map_err(|_| bad())?;
    if let Some(message) = state["error"].as_str() {
        return Err(message.into());
    }
    let len = state["size"]
        .as_u64()
        .filter(|n| *n <= 4_000_000)
        .ok_or_else(bad)?;
    let pixels = if len == 0 {
        None
    } else {
        let mut bytes = vec![0; len as usize];
        input.read_exact(&mut bytes).map_err(|_| bad())?;
        let mut decoder =
            image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(2 * SIDE);
        limits.max_image_height = Some(2 * SIDE);
        limits.max_alloc = Some(8 * 1024 * 1024);
        decoder.limits(limits);
        let frame = decoder.decode().map_err(|_| bad())?;
        let side = frame.width();
        if frame.height() != side || (side != SIDE && side != 2 * SIDE) {
            return Err(bad());
        }
        Some((side, frame.into_rgba8().into_raw()))
    };
    Ok(Update { state, pixels })
}

fn run(
    viewer: &Path,
    model: &Path,
    mut mode: Mode,
    rx: &mpsc::Receiver<Message>,
    latest: &Latest,
) -> Result<(), String> {
    if !viewer.is_file() || !model.is_file() {
        return Err("Viewer or model missing. Choose the files again.".into());
    }
    let script = Path::new("setup/waifu_service.py");
    if !script.is_file() {
        return Err("Launch Studio from the Kiku folder.".into());
    }
    let python = Path::new(if cfg!(windows) {
        ".venv/Scripts/python.exe"
    } else {
        ".venv/bin/python"
    });
    let mut cmd = Command::new(if python.is_file() {
        python
    } else {
        Path::new("python")
    });
    // Never inherit Discord, AI provider or Studio credentials into the viewer.
    cmd.env_clear();
    for key in [
        "PATH",
        "SystemRoot",
        "WINDIR",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "PROGRAMDATA",
        "PROGRAMFILES",
        "TEMP",
        "TMP",
        "JAVA_HOME",
        "HOME",
        "LANG",
        "SystemDrive",
        "ComSpec",
        "PATHEXT",
        "PROCESSOR_ARCHITECTURE",
        "NUMBER_OF_PROCESSORS",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd
        .args(["-I", "-B", "-u"])
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Cannot launch the viewer helper. Check Python and the Kiku setup.")?;
    let result = (|| {
        let mut input = BufReader::new(child.stdout.take().ok_or(IO_ERROR)?);
        let mut output = child.stdin.take().ok_or(IO_ERROR)?;
        writeln!(output, "{}", json!({"viewer":viewer,"model":model})).map_err(|_| IO_ERROR)?;
        let mut next_signal = Instant::now();
        let mut drive = Value::Null;
        let mut pending = "";
        let mut mapped = false;
        let mut window_ack = 0u64;
        loop {
            let start = Instant::now();
            if !mode.drive || !mapped {
                drive = Value::Null;
                next_signal = start;
            } else if start >= next_signal {
                drive = bridge::avatar_drive().unwrap_or(Value::Null);
                let interval = if drive["inCall"] == true {
                    30
                } else if drive.is_null() {
                    1500
                } else {
                    200
                };
                next_signal = start + Duration::from_millis(interval);
            }
            let request = json!({"preview": mode.preview, "detail":mode.detail, "action":pending, "drive":drive});
            writeln!(output, "{request}").map_err(|_| IO_ERROR)?;
            if matches!(pending, "show" | "hide") {
                window_ack += 1;
            }
            pending = "";
            let mut update = read_update(&mut input)?;
            update.state["windowAck"] = json!(window_ack);
            mapped = update.state["tracking"] == true;
            update.state["connected"] = json!(drive["inCall"].is_boolean());
            update.state["inCall"] = json!(drive["inCall"] == true);
            update.state["speaking"] = json!(drive["mouth"].as_f64().unwrap_or(0.0) > 0.015);
            let delay = if mode.preview
                || update.state["inCall"] == true
                || update.state["testing"] == true
            {
                40
            } else {
                200
            };
            *latest.lock().map_err(|_| IO_ERROR)? = Some(update);
            match rx.recv_timeout(Duration::from_millis(delay).saturating_sub(start.elapsed())) {
                Ok(Message::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                Ok(Message::Action(action)) => pending = action,
                Ok(Message::Mode(next)) => mode = next,
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
        }
    })();
    // Closing stdin requests a clean shutdown even on decode or protocol errors.
    let _ = child.wait();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pipe_packets_are_bounded_and_do_not_consume_the_next_update() {
        let mut input = Cursor::new(b"{\"size\":0}\n{\"size\":0,\"visible\":true}\n");
        assert!(read_update(&mut input).unwrap().pixels.is_none());
        assert_eq!(read_update(&mut input).unwrap().state["visible"], true);
        for bad in [
            "{\"size\":999999999}\n",
            "{\"size\":100}\nbad",
            "{\"size\":1}\nx",
            "{\"size\":0}",
        ] {
            assert!(read_update(&mut Cursor::new(bad.as_bytes())).is_err());
        }
    }

    #[test]
    fn decodes_transparent_preview() {
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(SIDE, SIDE)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let data = bytes.into_inner();
        let mut packet = format!("{{\"size\":{}}}\n", data.len()).into_bytes();
        packet.extend(data);
        let (_, frame) = read_update(&mut Cursor::new(packet))
            .unwrap()
            .pixels
            .unwrap();
        assert_eq!(frame.len(), (SIDE * SIDE * 4) as usize);
        assert!(frame.iter().all(|v| *v == 0));
    }
}
