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

const SIDE: u32 = 128;
const MAX_PEOPLE: usize = 128;
const BATCH: usize = 4;
const RETRY: Duration = Duration::from_secs(90);
const REFRESH: Duration = Duration::from_secs(600);

pub fn discord_id(key: &str) -> Option<&str> {
    let id = key.strip_prefix("person:")?;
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
    img.resize_to_fill(SIDE, SIDE, FilterType::Triangle)
        .into_rgba8()
        .into_raw()
}

fn decode(data: &[u8], local: bool) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    match reader.format()? {
        ImageFormat::Png => (),
        ImageFormat::Jpeg | ImageFormat::WebP if local => (),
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
                        self.entries.insert(id, Entry::new(data, custom));
                        changed = true;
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

pub fn choose(st: &mut State, id: &str, file: Option<&Path>) {
    if st.brain_ui.dev || !st.brain_ui.view.has_node(id) {
        return;
    }
    let Some(path) = local_path(id) else { return };
    apply(st, id, file, &path);
}

fn apply(st: &mut State, id: &str, file: Option<&Path>, path: &Path) {
    let portraits = &mut st.brain_ui.portraits;
    st.brain_ui.notice.clear();
    if let Some(file) = file {
        let Some(data) = read_local(file) else {
            st.brain_ui.notice = "Choose a PNG, JPEG or WebP up to 8 MB and 4096 px.".into();
            return;
        };
        if std::fs::create_dir_all(path.parent().unwrap()).is_err()
            || image::save_buffer(path, &data, SIDE, SIDE, image::ColorType::Rgba8).is_err()
        {
            st.brain_ui.notice = "Could not save this local portrait.".into();
            return;
        }
        portraits
            .entries
            .insert(id.to_owned(), Entry::new(Some(data), true));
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
        apply(&mut s, KEY, Some(&source), &target);
        assert!(s.brain_ui.portraits.custom(KEY));
        assert_eq!(image::image_dimensions(&target).unwrap(), (SIDE, SIDE));
        apply(&mut s, KEY, Some(&dir), &target);
        assert!(!s.brain_ui.notice.is_empty() && read_local(&target).is_some());
        apply(&mut s, KEY, None, &target);
        assert!(!target.exists() && source.is_file());
        assert!(s.brain_ui.portraits.get(KEY).is_none());
        std::fs::remove_file(source).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
