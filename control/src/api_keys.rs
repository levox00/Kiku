use super::*;
use serde_json::Value;
use std::{collections::BTreeMap, thread, time::Duration};
use zeroize::Zeroizing;

const PROVIDERS: [(&str, &str); 3] = [
    ("api-fish", "Fish Audio"),
    ("api-elevenlabs", "ElevenLabs"),
    ("api-openrouter", "OpenRouter"),
];

type Job = thread::JoinHandle<Result<(Value, Option<Value>), String>>;

pub(super) struct Keys {
    drafts: [TextEdit; 3],
    status: Value,
    confirm: Option<usize>,
    job: Option<Job>,
    message: &'static str,
}

fn empty() -> TextEdit {
    TextEdit::new("").secure()
}

impl Default for Keys {
    fn default() -> Self {
        Self {
            drafts: [empty(), empty(), empty()],
            status: Value::Null,
            confirm: None,
            job: None,
            message: "",
        }
    }
}

pub(super) fn preview(s: &mut State) {
    seed_voice_api(s);
    s.tab = Tab::Settings;
    s.settings_section = SettingsSection::ApiKeys;
    s.api_keys.status = serde_json::json!({"api-fish":{"saved":true},"api-elevenlabs":{"saved":false},"api-openrouter":{"saved":false}});
}

pub(super) fn navigate(s: &mut State, visible: bool) {
    if !visible {
        s.api_keys.drafts = [empty(), empty(), empty()];
        s.api_keys.confirm = None;
    } else if !s.brain_ui.dev && s.api_keys.job.is_none() {
        s.api_keys.status = Value::Null;
        start(s, None);
    }
}

// None inspects presence only. Only an explicit, confirmed removal can write an empty key.
fn start(s: &mut State, change: Option<(usize, bool)>) {
    let keys = &mut s.api_keys;
    if keys.job.is_some() || s.brain_ui.dev {
        return;
    }
    let Some(root) = discord_bot::install_root().filter(|_| discord_bot::interactive()) else {
        keys.message = "Open the installed Studio locally to manage API keys.";
        return;
    };
    // Reserve room for JSON escaping so the secret buffer never needs to reallocate.
    let mut request = BTreeMap::new();
    let mut bytes = Zeroizing::new(Vec::with_capacity(2048 * 6 + 128));
    if let Some((i, remove)) = change {
        let id = PROVIDERS[i].0;
        if keys.status[id]["managed"] != false || (remove && keys.confirm != Some(i)) {
            return;
        }
        request.insert("provider", id);
        request.insert(
            "action",
            if remove {
                "remove-api-key"
            } else {
                "save-api-key"
            },
        );
        if !remove {
            let value = keys.drafts[i].text.trim();
            if value.is_empty() || value.len() > 2048 {
                keys.message = "Paste a single API key of up to 2048 characters.";
                return;
            }
            request.insert("value", value);
        }
    } else {
        request.insert("action", "api-keys");
    }
    serde_json::to_writer(&mut *bytes, &request).unwrap();
    if let Some((i, _)) = change {
        keys.drafts[i] = empty();
    }
    keys.confirm = None;
    keys.message = if change.is_some() {
        "Updating key…"
    } else {
        "Checking local settings…"
    };
    keys.job = Some(thread::spawn(move || {
        let mut result = discord_bot::configure(&root, bytes)?;
        let view = change.map(|(i, remove)| {
            // The authenticated host reads its own .env. The request only identifies a provider.
            let body = serde_json::json!({"action":"reload-key","id":PROVIDERS[i].0});
            result["removed"] = Value::Bool(remove);
            bridge::post("/api/tts", &body).unwrap_or_default()
        });
        Ok((result, view))
    }));
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let keys = &mut s.api_keys;
    let Some(job) = &keys.job else {
        return false;
    };
    if !job.is_finished() {
        tx.wake_after(Duration::from_millis(70));
        return false;
    }
    match keys
        .job
        .take()
        .unwrap()
        .join()
        .unwrap_or_else(|_| Err("tools".into()))
    {
        Ok((mut response, view)) => {
            keys.status = response["providers"].take();
            keys.message = match view {
                None => "",
                Some(v) if v["ok"] == true => {
                    s.tts_view = v;
                    if response["removed"] == true {
                        "Key removed."
                    } else {
                        "Key saved. Choose a voice in Voices."
                    }
                }
                Some(_) => "Local file updated. Restart the host before using this provider.",
            };
            speech_api::sync(s);
        }
        Err(code) => {
            keys.message = match code.as_str() {
                "invalid-key" => "Check the key for spaces or extra characters and paste it again.",
                "config-changed" => {
                    "Settings changed during the save. Reopen API keys and try again."
                }
                "managed-key" => "This key is managed by the system environment.",
                "tools" => "Studio setup is incomplete. Run setup again to manage API keys.",
                _ => "Could not access the local .env file. Check its permissions and format.",
            }
        }
    }
    true
}

fn provider(s: &State, i: usize) -> El {
    use discord_setup::action;
    let keys = &s.api_keys;
    let (id, name) = PROVIDERS[i];
    let status = &keys.status[id];
    let managed = status["managed"] == true;
    let saved = status["saved"] == true;
    let busy = keys.job.is_some();
    let label = if managed {
        "Managed by environment"
    } else if saved {
        "Saved"
    } else if status.is_null() {
        "Unavailable"
    } else {
        "No key saved"
    };
    let mut panel = card_frame(s, id).child(
        row()
            .w_full()
            .center_y()
            .flex_wrap()
            .gap(10.)
            .child(
                text(name)
                    .font(rune::TextStyle::new(18., 620.))
                    .color(ink()),
            )
            .child(text(label).font(type_::LABEL).color(if saved {
                s.tint.accent()
            } else {
                muted()
            })),
    );
    if managed || status.is_null() {
        return panel;
    }
    let input = ["fish-api-key", "eleven-api-key", "openrouter-api-key"][i];
    let mut actions = row().w_full().center_y().flex_wrap().gap(8.);
    if keys.confirm == Some(i) {
        panel = panel.child(
            text(format!(
                "Remove the saved {name} key from this installation?"
            ))
            .font(type_::BODY)
            .color(ink())
            .w_full()
            .max_lines(4),
        );
        actions = actions
            .child(action(
                s,
                "keep-api-key",
                "Cancel",
                !busy,
                false,
                |st, _| st.api_keys.confirm = None,
            ))
            .child(action(
                s,
                "confirm-api-key",
                "Remove key",
                !busy,
                true,
                move |st, _| start(st, Some((i, true))),
            ));
    } else {
        panel = panel.child(
            discord_setup::input_frame(s, input)
                .child(icon(&integrations::SAFETY, 17.).color(muted()))
                .child(
                    text_input(&keys.drafts[i], type_::BODY)
                        .key(input)
                        .label(format!("{name} API key"))
                        .placeholder(
                            if saved {
                                "Paste a replacement key"
                            } else {
                                "Paste your API key"
                            },
                            dim(),
                        )
                        .single_line()
                        .secure()
                        .revealed(false)
                        .color(ink())
                        .grow(1.)
                        .min_w(0.)
                        .read_only(busy)
                        .disabled(busy)
                        .on_edit(move |st: &mut State| &mut st.api_keys.drafts[i]),
                ),
        );
        actions = actions.child(action(
            s,
            ["save-fish", "save-eleven", "save-openrouter"][i],
            if saved { "Replace key" } else { "Save key" },
            !busy && !keys.drafts[i].text.trim().is_empty(),
            true,
            move |st, _| start(st, Some((i, false))),
        ));
        if saved {
            actions = actions.child(action(
                s,
                ["remove-fish", "remove-eleven", "remove-openrouter"][i],
                "Remove",
                !busy,
                false,
                move |st, _| st.api_keys.confirm = Some(i),
            ));
        }
    }
    panel.child(actions)
}

pub(super) fn settings(s: &State) -> El {
    let description = "Keys are stored locally in plain text in .env. Saving a key does not contact the provider or switch voices.";
    let mut body = col().w_full().gap(14.).child(
        text(description)
            .font(type_::BODY)
            .color(muted())
            .w_full()
            .max_lines(6),
    );
    if !s.api_keys.message.is_empty() {
        body = body.child(
            text(s.api_keys.message)
                .font(type_::BODY)
                .color(ink())
                .w_full()
                .max_lines(5),
        );
    }
    body.child(provider(s, 0))
        .child(provider(s, 1))
        .child(provider(s, 2))
        .child(navigation::link(s, "api-keys-voices", Destination::Voices(false)).self_start())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Runtime;

    #[test]
    fn version_and_masked_keys_fit_compact_and_full_windows() {
        let package: Value = serde_json::from_str(include_str!("../../package.json")).unwrap();
        assert_eq!(
            updates::current(),
            format!("v{}", package["version"].as_str().unwrap())
        );
        for width in [460., 1180.] {
            let mut s = State::default();
            preview(&mut s);
            s.animations = false;
            let mut rt = Runtime::new(s, view, (width, 950.), rune::Env::new(true, 1.));
            rt.use_clipboard(&rune::clipboard::memory());
            rt.frame(0.);
            for key in [
                "studio-version",
                "settings-version",
                "fish-api-key",
                "eleven-api-key",
                "openrouter-api-key",
                "save-openrouter",
                "save-fish",
                "remove-fish",
                "save-eleven",
            ] {
                let [x, _, w, _] = rt.presented(key).expect(key).0;
                assert!(
                    x >= 0. && w > 0. && x + w <= width + 1.,
                    "{key} at {width}: {x} + {w}"
                );
            }
            const EXAMPLE: &str = "test-only.credential.example";
            rt.click("fish-api-key");
            rt.paste(EXAMPLE);
            rt.frame(0.1);
            let draft = &rt.state.api_keys.drafts[0];
            assert_eq!(draft.text, EXAMPLE);
            assert!(draft.is_secure() && draft.is_masked() && !draft.has_history());
            assert!(!format!("{draft:?}").contains(EXAMPLE));
            assert!(!rt.accessibility_json().to_string().contains(EXAMPLE));
            assert!(!format!("{:?}", rt.elements()).contains(EXAMPLE));
            rt.click("remove-fish");
            rt.frame(0.2);
            assert!(rt.presented("confirm-api-key").is_some());
            rt.click("keep-api-key");
            rt.frame(0.3);
            assert!(rt.state.api_keys.confirm.is_none());
            rt.click("api-keys-voices");
            rt.frame(0.4);
            assert!(rt.state.tab == Tab::Voices);
            assert!(
                rt.state
                    .api_keys
                    .drafts
                    .iter()
                    .all(|d| d.is_secure() && d.text.is_empty())
            );
            rt.click("tts-api-keys");
            rt.frame(0.5);
            assert!(
                rt.state.tab == Tab::Settings
                    && rt.state.settings_section == SettingsSection::ApiKeys
            );
            assert_eq!(rt.state.tts_view["model"], "api-fish");
        }
    }
}
