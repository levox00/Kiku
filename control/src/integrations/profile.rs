//! The server draft stays in memory. Only the cropped PNG travels to the bridge on Save.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{ImageDecoder, ImageFormat, ImageReader, imageops::FilterType};
use std::io::{Cursor, Read};
use std::path::Path;
use std::thread::JoinHandle;
use std::time::Duration;

const MAX_FILE: u64 = 8 * 1024 * 1024;
const MAX_PNG: usize = 384 * 1024;
const SIDE: u32 = 256;
const INVALID: &str = "Choose a PNG or JPEG up to 8 MiB and 4096 pixels per side.";

pub(super) enum Avatar {
    Keep,
    Reset,
    Replace(Vec<u8>, rune::Pixels),
}

impl Avatar {
    pub(super) fn value(&self, original: &Value) -> Value {
        match self {
            Self::Keep => original.clone(),
            Self::Reset => Value::Null,
            Self::Replace(png, _) => {
                format!("data:image/png;base64,{}", STANDARD.encode(png)).into()
            }
        }
    }
}

fn crop(bytes: &[u8]) -> Result<Vec<u8>, &'static str> {
    if bytes.len() as u64 > MAX_FILE {
        return Err(INVALID);
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| INVALID)?;
    if !matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Jpeg)) {
        return Err(INVALID);
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|_| INVALID)?;
    let orientation = decoder.orientation().map_err(|_| INVALID)?;
    let mut source = image::DynamicImage::from_decoder(decoder).map_err(|_| INVALID)?;
    source.apply_orientation(orientation);
    let (w, h) = (source.width(), source.height());
    let side = w.min(h);
    if side == 0 {
        return Err(INVALID);
    }
    let rgba = source
        .crop_imm((w - side) / 2, (h - side) / 2, side, side)
        .resize_exact(SIDE, SIDE, FilterType::Triangle)
        .into_rgba8();
    let mut png = Cursor::new(Vec::new());
    rgba.write_to(&mut png, ImageFormat::Png)
        .map_err(|_| INVALID)?;
    if png.position() > MAX_PNG as u64 {
        return Err(INVALID);
    }
    Ok(png.into_inner())
}

fn import(path: &Path) -> Result<Vec<u8>, &'static str> {
    let file = std::fs::File::open(path)
        .map_err(|_| "Could not open this picture. Choose a readable file.")?;
    let info = file.metadata().map_err(|_| INVALID)?;
    if !info.is_file() || info.len() > MAX_FILE {
        return Err(INVALID);
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    crop(&bytes)
}

enum Work {
    Import(JoinHandle<Result<Vec<u8>, &'static str>>),
    Save(JoinHandle<Result<Value, String>>),
}

pub(super) struct Task {
    guild: String,
    revision: String,
    work: Work,
}

impl Task {
    pub(super) fn status(&self) -> &'static str {
        match self.work {
            Work::Import(_) => "Preparing a local picture preview…",
            Work::Save(_) => "Saving the server profile. Waiting for Discord…",
        }
    }
    fn finished(&self) -> bool {
        match &self.work {
            Work::Import(job) => job.is_finished(),
            Work::Save(job) => job.is_finished(),
        }
    }
    pub(super) fn saving_here(&self, s: &State) -> bool {
        matches!(self.work, Work::Save(_)) && self.guild == Choice::Server.selection(s)
    }
}

fn identity(s: &State) -> Option<(String, String)> {
    if active(s) != Some("profile") || s.integrations.profile_task.is_some() {
        return None;
    }
    Some((
        s.integrations.current()?.id.clone(),
        current(s)?.form.revision.clone(),
    ))
}

fn apply_avatar(form: &mut Form, choice: Avatar) {
    for f in form.sections.iter_mut().flat_map(|x| &mut x.fields) {
        if let Input::Avatar(ref mut value) = f.input {
            *value = choice;
            break;
        }
    }
}

fn pick(s: &mut State, tx: &mut Tx) {
    let Some((guild, revision)) = identity(s) else {
        return;
    };
    let options = rune::FileDialogOptions {
        title: "Choose server avatar".into(),
        ..Default::default()
    }
    .filter("PNG or JPEG", &["png", "jpg", "jpeg"])
    .add_to_recent(false);
    tx.open_file(options, move |st: &mut State, result, tx| {
        if !identity(st).is_some_and(|(id, rev)| id == guild && rev == revision) {
            return;
        }
        match result {
            Ok(Some(file)) => {
                let work = Work::Import(std::thread::spawn(move || import(&file)));
                st.integrations.profile_task = Some(Task {
                    guild: guild.clone(),
                    revision: revision.clone(),
                    work,
                });
                tx.wake_after(Duration::from_millis(30));
            }
            Ok(None) => (),
            Err(_) => {
                st.integrations.notice = "Could not open the picture picker. Try again.".into()
            }
        }
    });
}

pub(super) fn save(s: &mut State, tx: &mut Tx) {
    let Some((guild, revision)) = identity(s) else {
        return;
    };
    let Some(page) = current(s) else {
        return;
    };
    if s.integrations.offline || !page.form.dirty() {
        return;
    }
    let body = match page.request(&guild, "profile") {
        Ok(payload) => payload,
        Err(message) => {
            s.integrations.notice = message;
            return;
        }
    };
    if s.brain_ui.dev {
        s.integrations.notice = "Demo only. No changes were saved.".into();
        return;
    }
    let work = Work::Save(std::thread::spawn(move || {
        bridge::save_server_profile(&body)
    }));
    s.integrations.profile_task = Some(Task {
        guild,
        revision,
        work,
    });
    tx.wake_after(Duration::from_millis(30));
}

fn finish(task: Task, panel: &mut Integrations) -> Result<&'static str, String> {
    let refresh = "Refresh to check the saved server profile.".to_owned();
    let page = panel
        .servers
        .iter_mut()
        .find(|g| g.id == task.guild)
        .and_then(|g| g.pages.get_mut("profile"))
        .ok_or_else(|| refresh.clone())?;
    if page.form.revision != task.revision || page.conflict() {
        return Err(refresh);
    }
    match task.work {
        Work::Import(job) => {
            let png = job.join().map_err(|_| INVALID)??;
            let pixels = rune::Pixels::new();
            let rgba = image::load_from_memory_with_format(&png, ImageFormat::Png)
                .map_err(|_| INVALID)?
                .into_rgba8();
            pixels.set(SIDE, SIDE, rgba.into_raw());
            apply_avatar(&mut page.form, Avatar::Replace(png, pixels));
            Ok("Picture ready. Save to apply the new server profile.")
        }
        Work::Save(job) => {
            let data = job
                .join()
                .map_err(|_| refresh.clone())?
                .map_err(|err| format!("Could not confirm changes. {}", summary(&err)))?;
            if data["ok"] != true {
                return Err(refresh);
            }
            let latest = data["servers"]
                .as_array()
                .and_then(|servers| servers.iter().find(|g| g["id"] == task.guild))
                .and_then(|g| g["pages"].as_array())
                .and_then(|pages| pages.iter().find(|p| p["id"] == "profile"))
                .ok_or_else(|| refresh.clone())?;
            let form = Form::parse(latest).ok_or(refresh)?;
            // A late save must not overwrite edits to other servers or integration pages.
            *page = Page {
                latest: latest.clone(),
                form,
            };
            Ok("Server profile saved.")
        }
    }
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(task) = &s.integrations.profile_task else {
        return false;
    };
    if !task.finished() {
        tx.wake_after(Duration::from_millis(50));
        return false;
    }
    let task = s.integrations.profile_task.take().unwrap();
    let here = active(s) == Some("profile") && Choice::Server.selection(s) == task.guild;
    let result = finish(task, &mut s.integrations);
    if here && !s.integrations.offline {
        s.integrations.notice = result.map(String::from).unwrap_or_else(|e| e);
    }
    true
}

fn button(s: &State, key: &str, label: &str) -> El {
    controls::button(
        s,
        key,
        el().h(34.0)
            .center()
            .px(11.0)
            .radius(8.0)
            .role("button")
            .label(label.to_string())
            .focusable(true)
            .press_on_return()
            .child(text(label.to_string()).font(type_::LABEL).color(ink())),
    )
}

pub(super) fn cancel_button(s: &State) -> El {
    button(s, "profile-cancel", "Cancel")
        .h(40.0)
        .on_press(|st: &mut State| {
            if identity(st).is_some()
                && let Some(page) = current(st)
                && let Some(form) = Form::parse(&page.latest)
            {
                *edit(st) = form;
            }
        })
}

pub(super) fn reset_name(s: &State, empty: bool) -> El {
    let key = "profile-reset-name";
    let action = button(s, key, "Reset nickname").self_start();
    if empty {
        return action.disabled(true).opacity(0.5);
    }
    action.on_press(|st: &mut State| {
        if identity(st).is_none() {
            return;
        }
        let fields = edit(st)
            .sections
            .iter_mut()
            .flat_map(|section| &mut section.fields);
        for f in fields {
            if f.key == "nickname"
                && let Input::Text { edit, .. } = &mut f.input
            {
                *edit = TextEdit::new("");
            }
        }
    })
}

pub(super) fn picture(s: &State, key: &str, choice: &Avatar, custom: bool) -> El {
    let status = match choice {
        Avatar::Keep if custom => "Custom server avatar",
        Avatar::Keep => "Global Discord avatar",
        Avatar::Reset => "Will use the global Discord avatar",
        Avatar::Replace(_, _) => "New picture preview",
    };
    let mut info = row().w_full().gap(10.0).center_y();
    if let Avatar::Replace(_, pixels) = choice {
        info = info.child(
            el().size(48.0, 48.0)
                .radius(24.0)
                .clip_rounded(24.0)
                .pixels(pixels),
        );
    }
    info = info.child(
        text(status)
            .font(type_::LABEL)
            .color(ink())
            .min_w(0.0)
            .grow(1.0)
            .wrap_anywhere(),
    );
    let mut actions = row()
        .w_full()
        .gap(8.0)
        .flex_wrap()
        .child(button(s, key, "Choose picture").on_press_tx(pick));
    if custom && !matches!(choice, Avatar::Reset) {
        actions = actions.child(button(s, "profile-reset-avatar", "Reset picture").on_press(
            |st: &mut State| {
                if identity(st).is_some() {
                    apply_avatar(edit(st), Avatar::Reset);
                }
            },
        ));
    }
    if !matches!(choice, Avatar::Keep) {
        actions = actions.child(button(s, "profile-undo-avatar", "Undo picture").on_press(
            |st: &mut State| {
                if identity(st).is_some() {
                    apply_avatar(edit(st), Avatar::Keep);
                }
            },
        ));
    }
    col().w_full().gap(8.0).child(info).child(actions)
}

pub(super) fn saved_names(s: &State, page: &Page) -> El {
    let name = page.latest["displayName"].as_str().unwrap_or_default();
    let speaker = page.latest["conversationName"]
        .as_str()
        .filter(|v| !v.is_empty())
        .unwrap_or("Character default");
    let mut names = row().w_full().center_y().gap(12.0).flex_wrap();
    for (label, value) in [("Discord name", name), ("Conversation name", speaker)] {
        names = names.child(
            col()
                .grow(1.0)
                .min_w(120.0)
                .gap(3.0)
                .child(text(label).font(type_::LABEL).color(muted()))
                .child(
                    text(value.to_owned())
                        .font(type_::BODY)
                        .color(ink())
                        .w_full()
                        .wrap_anywhere(),
                ),
        );
    }
    card_frame(s, "profile-current")
        .key("profile-current")
        .child(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(fmt: ImageFormat, width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        let img = image::DynamicImage::new_rgb8(width, height);
        img.write_to(&mut bytes, fmt).unwrap();
        bytes.into_inner()
    }

    fn task(work: Work) -> Task {
        Task {
            guild: "demo".into(),
            revision: "sample".into(),
            work,
        }
    }

    #[test]
    fn only_a_bounded_reencoded_square_png_enters_the_named_server_request() {
        let mut s = State::default();
        preview(&mut s, &demo(), "profile");
        for format in [ImageFormat::Png, ImageFormat::Jpeg] {
            let input = photo(format, 72, 48);
            let work = Work::Import(std::thread::spawn(move || crop(&input)));
            finish(task(work), &mut s.integrations).unwrap();
            let body = current(&s).unwrap().request("demo", "profile").unwrap();
            let avatar = body["settings"]["avatar"].as_str().unwrap();
            let png = STANDARD
                .decode(avatar.strip_prefix("data:image/png;base64,").unwrap())
                .unwrap();
            assert!(png.len() <= MAX_PNG && body.to_string().len() < 530 * 1024);
            let picture = image::load_from_memory_with_format(&png, ImageFormat::Png).unwrap();
            assert_eq!((picture.width(), picture.height()), (SIDE, SIDE));
            assert_eq!(body["settings"]["nickname"], "Luna");
            assert_eq!(body["settings"]["inheritName"], true);
            Choice::Server.choose(&mut s, "second");
            assert!(!current(&s).unwrap().form.dirty());
            Choice::Server.choose(&mut s, "demo");
            assert!(current(&s).unwrap().form.dirty());
            s.integrations.update(&demo(), None).unwrap();
            assert_eq!(
                current(&s).unwrap().request("demo", "profile").unwrap(),
                body
            );
        }
        assert!(crop(&photo(ImageFormat::Png, 4097, 1)).is_err());
        assert!(crop(&photo(ImageFormat::Bmp, 32, 32)).is_err());
        assert!(crop(&vec![0; MAX_FILE as usize + 1]).is_err());
        assert!(crop(b"plain text").is_err());
    }

    #[test]
    fn pending_result_never_clears_another_server_or_another_revision() {
        let mut s = State::default();
        preview(&mut s, &demo(), "profile");
        apply_avatar(edit(&mut s), Avatar::Reset);
        let work = Work::Save(std::thread::spawn(|| {
            Err("Allow Change Nickname for the bot on this server.".into())
        }));
        assert!(
            finish(task(work), &mut s.integrations)
                .unwrap_err()
                .contains("Change Nickname")
        );
        assert!(current(&s).unwrap().form.dirty());
        Choice::Server.choose(&mut s, "second");
        apply_avatar(edit(&mut s), Avatar::Reset);
        let work = Work::Save(std::thread::spawn(|| Ok(demo())));
        finish(task(work), &mut s.integrations).unwrap();
        assert_eq!(Choice::Server.selection(&s), "second");
        assert!(current(&s).unwrap().form.dirty());
        Choice::Server.choose(&mut s, "demo");
        assert!(!current(&s).unwrap().form.dirty());
        apply_avatar(edit(&mut s), Avatar::Reset);
        edit(&mut s).revision = "different".into();
        let work = Work::Save(std::thread::spawn(|| Ok(demo())));
        assert!(finish(task(work), &mut s.integrations).is_err());
        assert!(current(&s).unwrap().form.dirty());
    }
}
pub(super) fn sample() -> Value {
    json!({
        "id":"profile","title":"Server profile","revision":"sample",
        "description":"Change how the bot appears on this server. Other servers and the global profile stay the same.",
        "displayName":"Luna","conversationName":"Luna",
        "settings":{"nickname":"Luna","inheritName":true,"avatar":"custom"},
        "sections":[
            {"title":"Discord profile","fields":[
                {"type":"text","key":"nickname","label":"Server nickname","help":"Leave blank to use the Discord display name.","maxLength":32},
                {"type":"avatar","key":"avatar","label":"Server avatar","help":"Choose a PNG or JPEG. Discord receives the cropped image when you save."}
            ]},
            {"title":"Conversations","fields":[
                {"type":"toggle","key":"inheritName","label":"Use Discord name in conversations",
                  "help":"Follow the bot’s current name on this server in chat and Cascade. Rejoin a Duplex call to update the name."}
            ]}
        ]
    })
}
