//! GitHub release checks run independently of the bot and audio engines.
//! Only the installed helper can prepare files. Restart needs a second click.
use super::*;
use discord_setup::action;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::process::{ChildStdin, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_secs(3600);
const PAGE: &str = "https://github.com/levox00/Kiku/releases/tag/";

#[derive(Default)]
pub(super) struct Updates {
    enabled: bool,
    next: Option<Instant>,
    message: String,
    tag: String,
    dismissed: String,
    show: bool,
    manual: bool,
    preparing: bool,
    ready: bool,
    events: Option<Receiver<Value>>,
    input: Option<ChildStdin>,
}

pub(super) fn current() -> &'static str {
    static VERSION: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let package: Value = serde_json::from_str(include_str!("../../package.json")).unwrap();
        format!("v{}", package["version"].as_str().unwrap())
    });
    VERSION.as_str()
}

pub(super) fn init(s: &mut State) {
    if !cfg!(windows) || s.brain_ui.dev || !discord_bot::interactive() {
        return;
    }
    let Some(root) = discord_bot::install_root() else {
        return;
    };
    // Only the canonical Windows installation can be switched in place.
    if std::env::current_exe().ok() != Some(root.join("control/target/debug/kiku-studio.exe")) {
        return;
    }
    s.updates.enabled = true;
    begin(s, false, false);
}

fn begin(s: &mut State, prepare: bool, manual: bool) {
    let u = &mut s.updates;
    if !u.enabled || u.events.is_some() || s.brain_ui.dev {
        return;
    }
    u.next = Some(Instant::now() + INTERVAL);
    u.manual = manual;
    u.preparing = prepare;
    u.message = if prepare {
        "Verifying the release…"
    } else {
        "Checking GitHub…"
    }
    .into();
    let (send, events) = mpsc::channel();
    u.events = Some(events);
    let Some(root) = discord_bot::install_root() else {
        return;
    };
    let Ok(mut node) = discord_bot::node_command(&root) else {
        return;
    };
    node.arg(root.join("setup/studio-update.mjs"))
        .arg(if prepare { "prepare" } else { "check" })
        .arg(current());
    if prepare {
        node.arg(&u.tag)
            .arg(std::process::id().to_string())
            .stdin(Stdio::piped());
    }
    let Ok(mut child) = node.spawn() else { return };
    u.input = child.stdin.take();
    std::thread::spawn(move || {
        let out = child.stdout.take().unwrap();
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str(&line)
                && send.send(v).is_err()
            {
                break;
            }
        }
        let _ = child.wait();
    });
}

fn error(code: &str) -> &'static str {
    match code {
        "network" => "GitHub is unavailable. Check your connection and try again.",
        "checkout" => {
            "Update from the official Kiku repository on main. Keep local commits on a separate branch."
        }
        "changes" => "Local edits detected. Install Kiku Studio separately using the Windows installer on GitHub.",
        "release" => "The release changed or could not be verified. Check for updates again.",
        "build" => "Build failed. Check Rust, the Windows SDK, C++ tools and free disk space.",
        "dependencies" => "Could not install dependencies. Check Node.js, npm and your network.",
        "git" => "Git could not fetch the release. Check Git and your connection.",
        _ => "Update unavailable. Check the installation, free space and network, then try again.",
    }
}

impl Updates {
    fn receive(&mut self, v: Value) {
        let event = v["event"].as_str().unwrap_or("");
        self.message = match event {
            "checked" => {
                self.events = None;
                self.tag = v["tag"].as_str().unwrap_or_default().into();
                if self.tag.is_empty() {
                    self.show = false;
                    "You are up to date."
                } else {
                    self.show = self.manual || self.tag != self.dismissed;
                    "A new stable release is available."
                }
            }
            "fetch" => "Downloading the verified release…",
            "dependencies" => "Preparing Node.js dependencies…",
            "build" => "Building Kiku Studio. This may take several minutes.",
            "ready" => {
                self.ready = true;
                self.show = true;
                "The update is ready. Restart to finish installing it."
            }
            _ => {
                self.events = None;
                self.input = None;
                self.ready = false;
                self.show = self.preparing || self.manual;
                self.preparing = false;
                self.tag.clear();
                error(v["code"].as_str().unwrap_or(""))
            }
        }
        .into();
    }
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let u = &mut s.updates;
    if !u.enabled || s.brain_ui.dev {
        return false;
    }
    if let Some(rx) = &u.events {
        tx.wake_after(Duration::from_millis(300));
        let event = match rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Disconnected) => Value::Null,
            Err(mpsc::TryRecvError::Empty) => return false,
        };
        u.receive(event);
        return true;
    }
    if u.next.is_some_and(|t| Instant::now() >= t) && !u.show {
        begin(s, false, false);
        return true;
    }
    false
}

fn busy(s: &State) -> bool {
    s.joined
        || s.discord.busy
        || s.discord.starting
        || s.unload_pending
        || s.tts_save.is_some()
        || s.model_switching
        || s.model_loading
        || s.model_job["running"] == true
        || s.test_status["running"] == true
        || s.resident_models["running"] == true
}

pub(super) fn visible(s: &State) -> bool {
    s.updates.show
        && !s.discord.dialog
        && !moderation::permissions_open(s)
        && s.dropdown.is_none()
        && !busy(s)
}

fn later(s: &mut State) {
    s.updates.show = false;
    s.updates.dismissed = s.updates.tag.clone();
}

fn restart(s: &mut State, tx: &mut Tx) {
    if s.brain_ui.dev || !s.updates.ready || busy(s) || s.updates.input.is_none() {
        return;
    }
    if !discord_bot::stop_for_update(s) {
        s.updates.message =
            "Finish any ongoing work and stop any bot started outside Studio. Then try again."
                .into();
        return;
    }
    if s.updates
        .input
        .take()
        .unwrap()
        .write_all(b"install\n")
        .is_ok()
    {
        tx.close_window();
    } else {
        s.updates.receive(Value::Null);
    }
}

fn caption(value: impl Into<String>) -> El {
    text(value.into())
        .font(type_::BODY)
        .color(muted())
        .w_full()
        .wrap_anywhere()
}

pub(super) fn settings(s: &State) -> El {
    let u = &s.updates;
    let message = if s.brain_ui.dev {
        "Update checks are disabled in previews."
    } else if !u.enabled {
        "Open the installed Windows app to check for updates."
    } else if busy(s) {
        "Finish the current call or operation to manage Studio updates."
    } else {
        u.message.as_str()
    };
    let review = u.preparing || !u.tag.is_empty();
    card(
        s,
        "STUDIO UPDATES",
        col()
            .w_full()
            .gap(10.)
            .child(
                text(format!("Kiku Studio  {}", current()))
                    .font(type_::BODY)
                    .color(ink()),
            )
            .child(caption(message))
            .child(action(
                s,
                "studio-check",
                if review {
                    "View update"
                } else {
                    "Check for updates"
                },
                u.enabled && (review || u.events.is_none()) && !busy(s),
                false,
                move |st, _| {
                    if review {
                        st.updates.show = true;
                    } else {
                        begin(st, false, true);
                    }
                },
            )),
    )
}

pub(super) fn overlay(s: &State, root: El, width: f32, height: f32) -> El {
    if !visible(s) {
        return root;
    }
    let u = &s.updates;
    let top = if width < 680. { 32. } else { 58. };
    let compact = width < 540. || height < 520.;
    let gap = if compact { 12. } else { 18. };
    let title = if u.ready {
        "Ready to restart"
    } else if u.preparing {
        "Preparing update"
    } else if u.tag.is_empty() {
        "Studio updates"
    } else {
        "Update available"
    };
    let mut body = col().w_full().gap(10.);
    if !u.tag.is_empty() {
        let url = format!("{PAGE}{}", u.tag);
        body = body
            .child(
                row()
                    .w_full()
                    .center_y()
                    .gap(10.)
                    .flex_wrap()
                    .child(text(current()).font(type_::BODY).color(muted()))
                    .child(icon(&navigation::ARROW, 16.).color(muted()))
                    .child(
                        text(u.tag.clone())
                            .font(rune::TextStyle::new(16., 650.))
                            .color(s.tint.accent()),
                    ),
            )
            .child(pressable(
                row()
                    .key("studio-notes")
                    .role("link")
                    .label("Release notes on GitHub")
                    .focusable(true)
                    .press_on_return()
                    .h(26.)
                    .gap(6.)
                    .center_y()
                    .on_press_tx(move |_: &mut State, tx| {
                        let _ = tx.open_url(&url);
                    })
                    .child(
                        text("Release notes on GitHub")
                            .font(type_::LABEL)
                            .color(s.tint.accent()),
                    )
                    .child(icon(&navigation::ARROW, 14.).color(s.tint.accent())),
            ));
    }
    body = body.child(caption(&u.message).role("status"));
    if !u.tag.is_empty() {
        body=body.child(caption(if u.ready {"Save your work before restarting Studio."}
            else if u.preparing {"You can keep working. Studio will ask before restarting."}
            else {"Studio prepares the update separately. Your models, memories and settings stay in place."}));
    }
    let mut buttons = row()
        .w_full()
        .gap(8.)
        .flex_wrap()
        .center_y()
        .child(el().grow(1.))
        .child(action(
            s,
            "studio-later",
            if u.preparing && !u.ready {
                "Hide"
            } else {
                "Later"
            },
            true,
            false,
            |st, _| later(st),
        ));
    if u.ready {
        buttons = buttons.child(action(
            s,
            "studio-restart",
            "Restart and install",
            true,
            true,
            restart,
        ));
    } else if !u.preparing {
        let prepare = !u.tag.is_empty();
        buttons = buttons.child(action(
            s,
            "studio-update",
            if prepare { "Update now" } else { "Check again" },
            true,
            true,
            move |st, _| {
                if !prepare {
                    st.updates.show = false;
                }
                begin(st, prepare, true);
            },
        ));
    }
    let dialog = card_frame(s, "studio-update-popup")
        .key("studio-update-popup")
        .role("dialog")
        .label(title)
        .modal(false, later)
        .w((width - 24.).min(480.))
        .max_h((height - top - 24.).max(0.))
        .min_h(0.)
        .padding(if compact { 16. } else { 24. })
        .gap(gap)
        .child(
            row()
                .w_full()
                .center_y()
                .gap(12.)
                .child(icon(&ICON_KIKU, 34.).color(s.tint.accent()))
                .child(
                    text(title)
                        .font(rune::TextStyle::new(if compact { 19. } else { 22. }, 650.))
                        .color(ink()),
                ),
        )
        .child(
            col()
                .key("studio-update-info")
                .w_full()
                .min_h(0.)
                .shrink()
                .scroll(rune::ScrollSpec::default())
                .child(body),
        )
        .child(el().w_full().h(1.).fill(line()))
        .child(buttons);
    root.child(
        col()
            .key("studio-update-overlay")
            .absolute(0., 0.)
            .w_full()
            .h_full()
            .fill(base().alpha(0.8))
            .child(el().w_full().h(top).window_drag())
            .child(el().grow(1.).min_h(0.).w_full().center().child(dialog)),
    )
}

pub(super) fn preview(s: &mut State) {
    seed_workspace(s);
    s.updates.tag = "v0.29.0".into();
    s.updates.show = true;
    s.updates.message = "A new stable release is available.".into();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Key, KeyEvent, Runtime};
    use serde_json::json;

    #[test]
    fn prompts_wait_for_calls_and_respect_later() {
        let mut s = State::default();
        let available = json!({"event":"checked","tag":"v5.0.0"});
        s.updates.receive(available.clone());
        s.joined = true;
        assert!(!visible(&s));
        s.joined = false;
        s.discord.dialog = true;
        assert!(!visible(&s));
        s.discord.dialog = false;
        assert!(visible(&s));
        later(&mut s);
        s.updates.receive(available);
        assert!(!visible(&s));
        s.updates.receive(json!({"event":"checked","tag":"v5.1.0"}));
        assert!(visible(&s));
        s.updates.preparing = true;
        later(&mut s);
        s.updates.receive(json!({"event":"ready"}));
        assert!(visible(&s) && s.updates.ready);
        s.updates
            .receive(json!({"event":"failed","code":"changes"}));
        assert!(visible(&s) && !s.updates.ready && s.updates.message.contains("Local edits"));
        later(&mut s);
        s.updates
            .receive(json!({"event":"failed","code":"network"}));
        assert!(!visible(&s));
    }

    #[test]
    fn update_dialog_fits_and_escape_never_installs() {
        for size in [(420., 400.), (1280., 760.)] {
            let mut s = State::default();
            preview(&mut s);
            s.animations = false;
            let mut rt = Runtime::new(s, view, size, rune::Env::new(true, 1.));
            rt.frame(0.);
            for name in ["studio-update-popup", "studio-later", "studio-update"] {
                let [x, y, w, h] = rt.presented(name).unwrap().0;
                assert!(
                    x >= 0. && y >= 0. && w > 0. && h > 0. && x + w <= size.0 && y + h <= size.1
                );
            }
            rt.key(KeyEvent {
                key: Key::Escape,
                mods: Default::default(),
            });
            rt.frame(0.1);
            assert!(!rt.state.updates.show && rt.state.updates.input.is_none());
        }
    }
}
