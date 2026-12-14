//! Discord thumbnails live in memory. Only explicit local replacements are saved.
use crate::{State, brain::NodeKind, graph::GraphView};
use image::{DynamicImage, ImageFormat, ImageReader, imageops::FilterType};
use rune::{Pixels, Tx};
use std::{
    collections::HashMap,
    io::Cursor,
    path::{Path, PathBuf},
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub const IMAGES: &[&str] = &[
    "png", "jpg", "jpeg", "jfif", "webp", "gif", "bmp", "ico", "tif", "tiff",
];
pub const VIDEOS: &[&str] = &["mp4", "mov", "webm", "mkv"];
const SIDE: u32 = 128;
const MAX_PEOPLE: usize = 128;
const BATCH: usize = 4;
const RETRY: Duration = Duration::from_secs(90);
const REFRESH: Duration = Duration::from_secs(600);

pub fn discord_id(key: &str) -> Option<&str> {
    let id = key.strip_prefix("person:").or_else(|| key.strip_prefix("profile:"))?;
    ((17..=20).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_digit())).then_some(id)
}

fn local_path(key: &str) -> Option<PathBuf> {
    let id = discord_id(key)?;
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("Kiku")
            .join("portraits")
            .join(format!("{id}.png")),
    )
}

fn thumbnail(img: DynamicImage) -> Vec<u8> {
    // Crop before scaling so panoramic inputs never allocate a huge intermediate.
    let side = img.width().min(img.height());
    img.crop_imm(
        (img.width() - side) / 2,
        (img.height() - side) / 2,
        side,
        side,
    )
    .resize_exact(SIDE, SIDE, FilterType::Triangle)
    .into_rgba8()
    .into_raw()
}

fn decode(data: &[u8], local: bool) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    match reader.format()? {
        ImageFormat::Png => (),
        ImageFormat::Jpeg
        | ImageFormat::WebP
        | ImageFormat::Gif
        | ImageFormat::Bmp
        | ImageFormat::Ico
        | ImageFormat::Tiff
            if local =>
        {
            ()
        }
        _ => return None,
    }
    let mut limits = image::Limits::default();
    let max = if local { 4096 } else { 512 };
    limits.max_image_width = Some(max);
    limits.max_image_height = Some(max);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    Some(thumbnail(reader.decode().ok()?))
}

fn read_local(path: &Path) -> Option<Vec<u8>> {
    let meta = path.metadata().ok()?;
    if !meta.is_file() || meta.len() > 8 * 1024 * 1024 {
        return None;
    }
    decode(&std::fs::read(path).ok()?, true)
}

type ImportResult = Result<Vec<u8>, &'static str>;

fn import(path: &Path) -> ImportResult {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if VIDEOS.contains(&ext.as_str()) {
        let meta = path.metadata().map_err(|_| "Cannot open this video.")?;
        if !meta.is_file() || meta.len() > 64 * 1024 * 1024 {
            return Err("Choose a video up to 64 MB.");
        }
        let demuxer = if matches!(ext.as_str(), "mp4" | "mov") {
            "mov"
        } else {
            "matroska"
        };
        return video_frame(path, demuxer);
    }
    read_local(path).ok_or("Choose a supported image up to 8 MB and 4096 px.")
}

// Restrict FFmpeg to a local container and read just one cropped RGBA frame.
// No audio, remote playlist resolution, shell or temporary video files.
fn video_frame(path: &Path, demuxer: &str) -> ImportResult {
    use std::{
        io::Read,
        process::{Command, Stdio},
    };
    let mut ffmpeg = Command::new("ffmpeg");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        ffmpeg.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let size = (SIDE * SIDE * 4) as usize;
    let mut child = ffmpeg
        .args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-f",
            demuxer,
            "-max_pixels",
            "16777216",
            "-threads",
            "2",
            "-i",
        ])
        .arg(path)
        .args([
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-an",
            "-sn",
            "-dn",
            "-vf",
            &format!("crop='min(iw,ih)':'min(iw,ih)',scale={SIDE}:{SIDE}"),
            "-pix_fmt",
            "rgba",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| "Video import needs FFmpeg on PATH.")?;
    let stdout = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::with_capacity(size);
        stdout.take(size as u64 + 1).read_to_end(&mut bytes).ok()?;
        (bytes.len() == size).then_some(bytes)
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let pixels = reader.join().ok().flatten();
                return pixels
                    .filter(|_| status.success())
                    .ok_or("No readable video frame.");
            }
            Ok(None) if start.elapsed() < Duration::from_secs(8) => {
                std::thread::sleep(Duration::from_millis(25))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Video import timed out.");
            }
        }
    }
}

fn from_bridge(hex: &str) -> Option<Vec<u8>> {
    if hex.len() > 384 * 1024 || !hex.len().is_multiple_of(2) || !hex.is_ascii() {
        return None;
    }
    let data: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect::<Option<_>>()?;
    decode(&data, false)
}

struct Entry {
    pixels: Option<Pixels>,
    custom: bool,
    next: Instant,
}

impl Entry {
    fn new(data: Option<Vec<u8>>, custom: bool) -> Self {
        let next = Instant::now() + if data.is_some() { REFRESH } else { RETRY };
        let pixels = data.map(|rgba| {
            let pixels = Pixels::new();
            pixels.set(SIDE, SIDE, rgba);
            pixels
        });
        Self {
            pixels,
            custom,
            next,
        }
    }
}

type Batch = Vec<(String, Option<Vec<u8>>, bool)>;

fn load(keys: Vec<String>) -> Batch {
    let mut batch: Batch = keys
        .into_iter()
        .map(|key| {
            let local = local_path(&key).and_then(|p| read_local(&p));
            let custom = local.is_some();
            (key, local, custom)
        })
        .collect();
    let ids: Vec<_> = batch
        .iter()
        .filter(|(_, _, custom)| !custom)
        .filter_map(|(key, _, _)| discord_id(key))
        .collect();
    if !ids.is_empty() {
        if let Ok(result) = crate::bridge::brain_avatars(&ids) {
            for (key, data, custom) in &mut batch {
                if !*custom {
                    *data = discord_id(key)
                        .and_then(|id| result["avatars"][id].as_str())
                        .and_then(from_bridge);
                }
            }
        }
    }
    batch
}

#[derive(Default)]
pub struct Portraits {
    entries: HashMap<String, Entry>,
    worker: Option<JoinHandle<Batch>>,
    importing: Option<(String, JoinHandle<ImportResult>)>,
    check_at: Option<Instant>,
}

impl Portraits {
    pub fn get(&self, key: &str) -> Option<&Pixels> {
        self.entries.get(key)?.pixels.as_ref()
    }
    pub fn custom(&self, key: &str) -> bool {
        self.entries.get(key).is_some_and(|e| e.custom)
    }

    pub fn poll(&mut self, view: &GraphView, dirty: bool, tx: &mut Tx) -> bool {
        if dirty {
            self.entries.retain(|id, _| view.has_node(id));
            self.check_at = None;
        }
        let mut changed = false;
        if self.worker.as_ref().is_some_and(|job| job.is_finished()) {
            if let Ok(batch) = self.worker.take().unwrap().join() {
                for (id, data, custom) in batch {
                    if view.has_node(&id) && !self.custom(&id) {
                        if data.is_none() && self.get(&id).is_some() {
                            // A rate limit should not flash a previously loaded face back to initials.
                            self.entries.get_mut(&id).unwrap().next = Instant::now() + RETRY;
                        } else {
                            self.entries.insert(id, Entry::new(data, custom));
                            changed = true;
                        }
                    }
                }
            }
        }
        if !view.display.avatars {
            return changed;
        }
        let selected = view
            .selected
            .as_deref()
            .filter(|id| discord_id(id).is_some());
        let missing = selected.is_some_and(|id| !self.entries.contains_key(id));
        if self.worker.is_none() && (missing || self.check_at.is_none_or(|t| t <= Instant::now())) {
            let now = Instant::now();
            let people = view
                .nodes
                .iter()
                .filter(|n| n.kind == NodeKind::Person && discord_id(&n.id).is_some())
                .map(|n| n.id.as_str())
                .filter(|id| Some(*id) != selected);
            let visible: Vec<_> = selected
                .into_iter()
                .chain(people)
                .take(MAX_PEOPLE)
                .collect();
            self.entries.retain(|id, _| visible.contains(&id.as_str()));
            let keys: Vec<_> = visible
                .into_iter()
                .filter(|id| {
                    self.entries
                        .get(*id)
                        .is_none_or(|e| !e.custom && e.next <= now)
                })
                .take(BATCH)
                .map(str::to_owned)
                .collect();
            if keys.is_empty() {
                self.check_at = Some(now + Duration::from_secs(5));
            } else {
                self.worker = Some(std::thread::spawn(move || load(keys)));
            }
        }
        if self.worker.is_some() {
            tx.wake_after(Duration::from_millis(70));
        } else if let Some(at) = self.check_at {
            tx.wake_after(at.saturating_duration_since(Instant::now()));
        }
        changed
    }

    pub fn demo(&mut self) {
        let sheet =
            image::load_from_memory(include_bytes!("../../assets/demo-portraits.png")).unwrap();
        let tile = sheet.width() / 3;
        for (i, name) in ["Alex", "Mika", "Sam", "Robin", "Jules", "Noa"]
            .iter()
            .enumerate()
        {
            let i = i as u32;
            let face = sheet.crop_imm(i % 3 * tile, i / 3 * tile, tile, tile);
            self.entries.insert(
                format!("person:{name}"),
                Entry::new(Some(thumbnail(face)), false),
            );
        }
    }
}

pub fn choose(st: &mut State, id: &str, file: Option<PathBuf>, tx: &mut Tx) {
    if st.brain_ui.dev || !st.brain_ui.view.has_node(id) || discord_id(id).is_none() {
        return;
    }
    if st.brain_ui.portraits.importing.is_some() {
        st.brain_ui.notice = "Please wait for the current import.".into();
        return;
    }
    if let Some(file) = file {
        st.brain_ui.notice = "Loading picture…".into();
        let job = std::thread::spawn(move || import(&file));
        st.brain_ui.portraits.importing = Some((id.to_owned(), job));
        tx.wake_after(Duration::from_millis(30));
    } else if let Some(path) = local_path(id) {
        apply(st, id, None, &path);
    } else {
        st.brain_ui.notice = "Local portrait folder unavailable.".into();
    }
}

pub fn finish_import(st: &mut State, tx: &mut Tx) -> bool {
    let portraits = &mut st.brain_ui.portraits;
    let Some((_, job)) = &portraits.importing else {
        return false;
    };
    if !job.is_finished() {
        tx.wake_after(Duration::from_millis(30));
        return false;
    }
    let (id, job) = portraits.importing.take().unwrap();
    st.brain_ui.notice.clear();
    if st.brain_ui.view.has_node(&id) {
        if let Some(path) = local_path(&id) {
            apply(
                st,
                &id,
                Some(job.join().unwrap_or(Err("Could not decode picture."))),
                &path,
            );
        } else {
            st.brain_ui.notice = "Local portrait folder unavailable.".into();
        }
    }
    true
}

fn apply(st: &mut State, id: &str, replacement: Option<ImportResult>, path: &Path) {
    let portraits = &mut st.brain_ui.portraits;
    st.brain_ui.notice.clear();
    if let Some(result) = replacement {
        let data = match result {
            Ok(data) => data,
            Err(error) => {
                st.brain_ui.notice = error.into();
                return;
            }
        };
        // A failed write must leave the previous custom picture intact.
        let temp = path.with_extension(format!("{}.tmp", std::process::id()));
        if std::fs::create_dir_all(path.parent().unwrap()).is_err()
            || image::save_buffer_with_format(
                &temp,
                &data,
                SIDE,
                SIDE,
                image::ColorType::Rgba8,
                ImageFormat::Png,
            )
            .is_err()
            || std::fs::rename(&temp, path).is_err()
        {
            let _ = std::fs::remove_file(temp);
            st.brain_ui.notice = "Could not save this local portrait.".into();
            return;
        }
        portraits
            .entries
            .insert(id.to_owned(), Entry::new(Some(data), true));
        st.brain_ui.view.display.avatars = true;
    } else {
        if let Err(e) = std::fs::remove_file(path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                st.brain_ui.notice = "Could not reset this local portrait.".into();
                return;
            }
        }
        portraits.entries.remove(id);
        portraits.check_at = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const KEY: &str = "person:100000000000000001";

    fn png(width: u32) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(width, 2)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    #[test]
    fn only_person_snowflakes_can_form_file_paths() {
        assert_eq!(discord_id(KEY), Some("100000000000000001"));
        assert_eq!(discord_id("profile:100000000000000001"), discord_id(KEY));
        assert_eq!(discord_id("profile:../100000000000000001"), None);
        for bad in [
            "person:../100000000000000001",
            "person:Alex",
            "memory:100000000000000001",
            "person:123",
        ] {
            assert_eq!(discord_id(bad), None);
        }
    }

    #[test]
    fn bridge_rejects_malformed_or_oversized_images() {
        let hex: String = png(3).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(from_bridge(&hex).unwrap().len(), (4 * SIDE * SIDE) as usize);
        for bad in ["abc", "aaü", "oops", "ff00"] {
            assert!(from_bridge(bad).is_none());
        }
        assert!(decode(&png(513), false).is_none());
        assert!(decode(&png(4097), true).is_none());
    }

    #[test]
    fn supported_image_formats_decode_locally_but_bridge_only_accepts_png() {
        for format in [
            ImageFormat::Png,
            ImageFormat::Jpeg,
            ImageFormat::Gif,
            ImageFormat::WebP,
            ImageFormat::Tiff,
            ImageFormat::Ico,
            ImageFormat::Bmp,
        ] {
            let mut encoded = Cursor::new(Vec::new());
            let image = if format == ImageFormat::Jpeg {
                DynamicImage::new_rgb8(16, 16)
            } else {
                DynamicImage::new_rgba8(16, 16)
            };
            image.write_to(&mut encoded, format).unwrap();
            let bytes = encoded.into_inner();
            assert_eq!(
                decode(&bytes, true).unwrap().len(),
                (4 * SIDE * SIDE) as usize,
                "{format:?}"
            );
            assert_eq!(decode(&bytes, false).is_some(), format == ImageFormat::Png);
        }
    }

    #[test]
    fn animated_gif_uses_first_frame() {
        let mut bytes = vec![];
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        for value in [255, 0] {
            let frame = image::RgbaImage::from_pixel(8, 8, image::Rgba([value, 0, 0, 255]));
            encoder.encode_frame(image::Frame::new(frame)).unwrap();
        }
        drop(encoder);
        assert_eq!(&decode(&bytes, true).unwrap()[..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn local_override_survives_bad_input_and_can_reset_to_discord() {
        let dir = std::env::temp_dir().join(format!(
            "kiku-portrait-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir(&dir).unwrap();
        let source = dir.join("source.png");
        let target = dir.join("override.png");
        std::fs::write(&source, png(64)).unwrap();
        let mut s = State::default();
        apply(&mut s, KEY, Some(import(&source)), &target);
        assert!(s.brain_ui.portraits.custom(KEY));
        assert_eq!(image::image_dimensions(&target).unwrap(), (SIDE, SIDE));
        apply(&mut s, KEY, Some(import(&dir)), &target);
        assert!(!s.brain_ui.notice.is_empty() && read_local(&target).is_some());
        apply(&mut s, KEY, None, &target);
        assert!(!target.exists() && source.is_file());
        assert!(s.brain_ui.portraits.get(KEY).is_none());
        std::fs::remove_file(source).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
