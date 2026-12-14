use super::*;
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct DebugView {
    status: Value,
    show: bool,
    confirm: bool,
    notice: String,
}

pub(super) fn navigate(s: &mut State, visible: bool) {
    if s.brain_ui.dev {
        return;
    }
    s.channel_debug = DebugView::default();
    if visible {
        refresh(s);
    }
}

pub(super) fn refresh(s: &mut State) {
    if s.brain_ui.dev {
        return;
    }
    let v = &mut s.channel_debug;
    let result = if v.show {
        bridge::post("/api/channel-debug", &json!({"action":"recent"}))
    } else {
        bridge::get_private("/api/channel-debug")
    };
    v.status = result.unwrap_or_default();
}

fn update(s: &mut State, body: Value) {
    if s.brain_ui.dev {
        return;
    }
    let v = &mut s.channel_debug;
    v.confirm = false;
    v.notice.clear();
    match bridge::post("/api/channel-debug", &body) {
        Ok(value) if value["ok"] == true => {
            v.status = value;
            v.show = false;
            v.notice = if body["action"] == "clear" {
                "Local traces deleted."
            } else {
                "Settings saved."
            }
            .into();
        }
        _ => {
            v.notice =
                "Could not save this change. Check the host and local folder permissions.".into()
        }
    }
}

fn line_text(label: impl Into<String>) -> El {
    text(label.into())
        .font(type_::LABEL)
        .color(muted())
        .w_full()
        .max_lines(6)
}
fn toggle(
    s: &State,
    key: &str,
    label: &'static str,
    selected: bool,
    action: impl Fn(&mut State) + 'static,
) -> El {
    row()
        .w_full()
        .center_y()
        .gap(10.)
        .child(
            text(label)
                .font(type_::BODY)
                .color(ink())
                .grow(1.)
                .min_w(0.)
                .max_lines(3),
        )
        .child(switch(s, key, selected, label, action))
}

pub(super) fn settings(s: &State) -> El {
    let v = &s.channel_debug;
    let a = &v.status;
    if a["ok"] != true {
        return card(
            s,
            "CHANNEL DEBUG",
            col()
                .w_full()
                .gap(12.)
                .child(line_text(
                    "Connect the Studio host to inspect local channel logging.",
                ))
                .child(
                    model_action_button(s, "debug-retry", "Refresh", true, refresh).self_start(),
                ),
        );
    }
    let enabled = a["enabled"] == true;
    let personal = a["personal"] == true;
    let active = a["active"].as_u64().unwrap_or_default();
    let mut options=col().w_full().gap(12.)
        .child(toggle(s,"debug-enable","Log Discord voice conversations",enabled,move|st|
            update(st,json!({"action":"save","enabled":!enabled,"personal":personal}))))
        .child(line_text("Cascade calls only. Save recognized speech, Kiku’s replies, playback starts, timings and errors as local text. Microphone audio is never saved here."))
        .child(metric("Status",if enabled{format!("On · Active speakers {active}")}else{"Off".into()}));
    if a["canBind"] == true {
        options=options.child(toggle(s,"debug-personal","Include my operator account on every call",personal,move|st|
            update(st,json!({"action":"save","enabled":enabled,"personal":!personal}))))
            .child(line_text("Use this only for your own Discord operator account. The main switch must also be on."));
    }
    options=options.child(line_text("Each guest can opt in with /callstatus debug:true and stop with /callstatus debug:false. Reconnecting resets guest choices. Tell participants before logging."));
    if let Some(error) = a["error"].as_str().filter(|e| !e.is_empty()) {
        options = options.child(
            text(error.to_owned())
                .font(type_::BODY)
                .color(ink())
                .w_full()
                .max_lines(4),
        );
    }
    let mut store=col().w_full().gap(10.)
        .child(line_text("Private JSONL files in the Studio data folder under channel-debug. Files older than 7 days are removed automatically while the host runs. Turning logging off keeps existing files."));
    if v.confirm {
        store=store.child(line_text("Permanently delete all channel debug files from this computer? Brain memories are unaffected."))
        .child(row().w_full().flex_wrap().gap(8.)
            .child(model_action_button(s,"debug-cancel","Cancel",true,|st|st.channel_debug.confirm=false))
            .child(model_action_button(s,"debug-delete","Delete all traces",true,|st|update(st,json!({"action":"clear","confirm":true})))));
    } else {
        store = store.child(
            row()
                .w_full()
                .flex_wrap()
                .gap(8.)
                .child(model_action_button(
                    s,
                    "debug-show",
                    if v.show { "Hide recent" } else { "Show recent" },
                    true,
                    |st| {
                        st.channel_debug.show = !st.channel_debug.show;
                        refresh(st);
                    },
                ))
                .child(model_action_button(
                    s,
                    "debug-clear",
                    "Clear traces",
                    true,
                    |st| st.channel_debug.confirm = true,
                )),
        );
    }
    if !v.notice.is_empty() {
        store = store.child(line_text(v.notice.clone()));
    }
    let mut page = col()
        .w_full()
        .gap(14.)
        .child(card(s, "CHANNEL DEBUG", options))
        .child(card(s, "LOCAL STORAGE", store));
    if v.show {
        let mut recent = col().w_full().gap(10.);
        let rows = a["recent"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if rows.is_empty() {
            recent = recent.child(line_text("No recent events."));
        }
        for r in rows {
            let time = r["at"].as_str().and_then(|v| v.get(11..19)).unwrap_or("");
            let kind = r["event"].as_str().unwrap_or("");
            let who = r["speaker"].as_str().unwrap_or("");
            let turn = r["turn"].as_u64().unwrap_or_default();
            let mut item = col()
                .w_full()
                .gap(5.)
                .padding(10.)
                .radius(8.)
                .fill(panel())
                .child(line_text(format!("{time} UTC · #{turn} · {who} · {kind}")));
            if let Some(t) = r["text"].as_str() {
                item = item.child(
                    text(t.to_owned())
                        .font(type_::BODY)
                        .color(ink())
                        .w_full()
                        .max_lines(10),
                );
            }
            let mut info = Vec::new();
            for key in ["asr", "dialog", "voice", "engine"] {
                if let Some(m) = r[key].as_str() {
                    info.push(m.to_owned());
                }
            }
            for (key, label) in [
                ("brainLookupMs", "Brain"),
                ("firstTokenMs", "First token"),
                ("firstAudioMs", "First audio"),
                ("firstPlayoutMs", "Playback"),
            ] {
                if let Some(n) = r[key].as_u64() {
                    info.push(format!("{label} {n} ms"));
                }
            }
            if let Some(n) = r["brainHits"].as_u64() {
                info.push(format!("{n} memories"));
            }
            if r["repeatRetry"] == true {
                info.push("Retried repetition".into());
            }
            if !info.is_empty() {
                item = item.child(line_text(info.join(" · ")));
            }
            recent = recent.child(item);
        }
        page = page.child(card(s, "RECENT EVENTS · NEWEST FIRST", recent));
    }
    page
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trace_controls_fit_and_clearing_requires_confirmation() {
        for width in [460.,1040.] {
            let mut s=State::default();
            preview(&mut s);
            s.animations=false;
            let mut rt=rune::Runtime::new(s,view,(width,1200.),rune::Env::new(true,1.));
            rt.frame(0.);
            for key in ["debug-enable","debug-personal","debug-show","debug-clear"] {
                let [x,_,w,_]=rt.presented(key).expect(key).0;
                assert!(x>=0. && x+w<=width+1.);
            }
            assert!(rt.presented("debug-delete").is_none());
            rt.click("debug-clear");
            rt.frame(0.1);
            assert!(rt.presented("debug-delete").is_some());
            rt.click("debug-cancel");
            rt.frame(0.2);
            assert!(!rt.state.channel_debug.confirm);
        }
    }
}

pub(super) fn preview(s: &mut State) {
    seed_workspace(s);
    s.tab = Tab::Settings;
    s.settings_section = SettingsSection::Debug;
    s.channel_debug.status = json!({"ok":true,"enabled":true,"personal":true,"canBind":true,"active":1,
        "recent":[{"at":"2026-01-01T10:15:31Z","turn":2,"speaker":"Sam","event":"playback-start","text":"Your bike is green.","firstPlayoutMs":812},
                  {"at":"2026-01-01T10:15:30Z","turn":2,"speaker":"Sam","event":"input","text":"What color was my bike?","dialog":"Local dialogue","voice":"Local voice"}]});
    s.channel_debug.show = true;
}
