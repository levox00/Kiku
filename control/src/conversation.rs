use super::*;
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct Form {
    pub open: bool,
    pub status: Value,
    provider: String,
    models: Vec<String>,
    search: TextEdit,
    selected: String,
    shown: usize,
    free: bool,
    error: String,
    job: Option<std::thread::JoinHandle<Result<Value, String>>>,
}
impl Form {
    fn provider(&self) -> &str {
        if self.provider.is_empty() {
            "9router"
        } else {
            &self.provider
        }
    }
    fn matches(&self, id: &str) -> bool {
        let q = self.search.text.trim().to_ascii_lowercase();
        let lower = id.to_ascii_lowercase();
        (!self.free || lower.ends_with("-free") || lower.ends_with(":free")) && lower.contains(&q)
    }
    fn receive(&mut self, reply: Result<Value, String>) -> bool {
        let value = match reply {
            Ok(v) if v["ok"] == true => v,
            Ok(v) => {
                self.error = v["error"]
                    .as_str()
                    .unwrap_or("Could not change conversation.")
                    .to_owned();
                return false;
            }
            Err(e) => {
                self.error = e;
                return false;
            }
        };
        self.error.clear();
        if let Some(list) = value["models"].as_array() {
            self.models = list
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            let current = value["active"]["model"].as_str().unwrap_or("");
            self.selected = self
                .models
                .iter()
                .find(|id| id.as_str() == current && value["active"]["provider"] == self.provider())
                .or_else(|| self.models.first())
                .cloned()
                .unwrap_or_default();
            self.shown = 8;
            false
        } else {
            self.status = value;
            true
        }
    }
}

pub(super) fn open(s: &mut State) {
    s.conversation.open = true;
    if s.conversation.models.is_empty() {
        let provider = s.conversation.status["active"]["provider"]
            .as_str()
            .unwrap_or("9router")
            .to_owned();
        fetch(s, &provider);
    }
}
fn start(s: &mut State, action: &str) {
    if s.brain_ui.dev || s.conversation.job.is_some() {
        return;
    }
    let f = &mut s.conversation;
    let body = json!({"action":action,"provider":f.provider(),"model":f.selected});
    f.error.clear();
    f.job = Some(std::thread::spawn(move || bridge::conversation(&body)));
}
fn fetch(s: &mut State, provider: &str) {
    let f = &mut s.conversation;
    if f.job.is_some() {
        return;
    }
    f.provider = provider.to_owned();
    f.models.clear();
    f.selected.clear();
    f.search = TextEdit::new("");
    f.free = false;
    start(s, "fetch");
}
pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let f = &mut s.conversation;
    let Some(job) = &f.job else { return false };
    if !job.is_finished() {
        tx.wake_after(std::time::Duration::from_millis(100));
        return false;
    }
    let reply = f
        .job
        .take()
        .unwrap()
        .join()
        .unwrap_or_else(|_| Err("Conversation request interrupted.".into()));
    if f.receive(reply) {
        s.test_choices.remove("dialog");
        refresh_models(s);
        refresh_resident(s);
    }
    true
}
fn note(body: impl Into<String>, color: rune::Color) -> El {
    text(body.into())
        .font(type_::LABEL)
        .color(color)
        .w_full()
        .wrap_anywhere()
}
pub(super) fn panel_view(s: &State) -> El {
    let f = &s.conversation;
    let busy = f.job.is_some();
    let active = &f.status["active"];
    let locked = f.status["locked"] == true;
    let status = if locked {
        "Managed by environment settings".to_owned()
    } else if let Some(id) = active["model"].as_str() {
        format!(
            "{} · {id}",
            if active["provider"] == "9router" {
                "9Router"
            } else {
                "OpenRouter"
            }
        )
    } else {
        "Local models".to_owned()
    };
    let mut body = col()
        .w_full()
        .gap(12.)
        .child(note(format!("Active conversation  ·  {status}"), ink()));
    if !active.is_null() && !locked {
        body = body.child(
            model_action_button(s, "conversation-local", "Use local models", !busy, |st| {
                start(st, "local")
            })
            .self_start(),
        );
    }
    let mut providers = row().w_full().center_y().gap(8.).flex_wrap();
    for (id, label) in [
        ("9router", "9Router · Recommended"),
        ("openrouter", "OpenRouter"),
    ] {
        let selected = f.provider() == id;
        providers = providers.child(controls::tab(
            s,
            &format!("conversation-{id}"),
            selected,
            el().h(30.)
                .px(10.)
                .center()
                .radius(7.)
                .role("button")
                .label(label)
                .on_press(move |st: &mut State| {
                    if !selected {
                        fetch(st, id)
                    }
                })
                .child(
                    text(label)
                        .font(type_::LABEL)
                        .color(if selected { base() } else { ink() }),
                ),
        ));
    }
    providers = providers.child(el().grow(1.)).child(model_action_button(
        s,
        "conversation-fetch",
        if busy { "Working…" } else { "Fetch models" },
        !busy,
        |st| {
            let p = st.conversation.provider().to_owned();
            fetch(st, &p)
        },
    ));
    body=body.child(providers).child(note(if f.provider()=="9router"{
        "Run 9Router at localhost:20128 and connect TokenRouter for DeepSeek Free. You can also choose another connected provider."
    }else{"Add your OpenRouter key in Settings → API keys. Conversation and voice share this key."},muted()));
    if !f.error.is_empty() {
        body = body.child(note(f.error.clone(), oklch(0.8, 0.15, 30.)).role("alert"));
    }
    if !f.models.is_empty() {
        body=body.child(note("Using an API sends conversation text, names and relevant Brain context to the provider. Charges may apply. Free labels come from model IDs.",muted()));
        let matches: Vec<_> = f.models.iter().filter(|id| f.matches(id)).collect();
        let visible = matches.iter().any(|id| **id == f.selected);
        let same = active["model"] == f.selected && active["provider"] == f.provider();
        body = body.child(
            el().w_full()
                .h(36.)
                .padding(8.)
                .radius(7.)
                .fill(panel())
                .border(1., line())
                .child(
                    text_input(&f.search, type_::BODY)
                        .key("conversation-search")
                        .label("Search models")
                        .placeholder("Search by model or provider", dim())
                        .color(ink())
                        .w_full()
                        .on_edit(|st: &mut State| &mut st.conversation.search),
                ),
        );
        body = body.child(
            row()
                .w_full()
                .center_y()
                .gap(8.)
                .flex_wrap()
                .child(model_action_button(
                    s,
                    "conversation-free",
                    if f.free { "Show all" } else { "Free only" },
                    !busy,
                    |st| st.conversation.free = !st.conversation.free,
                ))
                .child(
                    text(format!("{} / {} models", matches.len(), f.models.len()))
                        .font(type_::LABEL)
                        .color(muted()),
                )
                .child(el().grow(1.))
                .child(model_action_button(
                    s,
                    "conversation-use",
                    if same && visible {
                        "Active model"
                    } else {
                        "Use API model"
                    },
                    !busy && visible && !same && !locked,
                    |st| start(st, "use"),
                )),
        );
        if visible {
            body = body.child(note(format!("Selected  ·  {}", f.selected), ink()));
        }
        if matches.is_empty() {
            body = body.child(note(
                "No matches. Try a different name or clear the free filter.",
                muted(),
            ));
        }
        for (i, id) in matches.iter().take(f.shown).enumerate() {
            let id = (**id).clone();
            let selected = f.selected == id;
            let name = id.clone();
            body = body.child(pressable(
                el().w_full()
                    .padding(10.)
                    .radius(8.)
                    .fill(if selected { raised() } else { panel() })
                    .border(1., if selected { ink() } else { line() })
                    .key(format!("conversation-row-{i}"))
                    .role("button")
                    .label(name.clone())
                    .focusable(true)
                    .press_on_return()
                    .on_press(move |st: &mut State| st.conversation.selected = id.clone())
                    .child(note(name, if selected { ink() } else { muted() })),
            ));
        }
        if matches.len() > f.shown {
            body = body.child(
                model_action_button(s, "conversation-more", "Show more models", !busy, |st| {
                    st.conversation.shown += 16
                })
                .self_start(),
            );
        }
    }
    card(s, "CONVERSATION API", body)
}
pub(super) fn preview(s: &mut State) {
    seed_workspace(s);
    s.tab = Tab::Models;
    s.conversation.open = true;
    s.conversation.receive(Ok(json!({"ok":true,"models":["tokenrouter/deepseek/deepseek-v4.1-flash-1017-free","oc/deepseek-v4.1-flash-free","nvidia/deepseek-ai/deepseek-v4.1-flash","cl/deepseek/deepseek-v4-pro"]})));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_and_free_filter_preserve_the_active_route() {
        let mut s = State::default();
        preview(&mut s);
        let f = &mut s.conversation;
        f.free = true;
        f.search = TextEdit::new("TOKENrouter");
        assert_eq!(f.models.iter().filter(|id| f.matches(id)).count(), 1);
        assert!(f.status["active"].is_null());
        assert!(!f.receive(Ok(json!({"ok":false,"error":"Unavailable"}))));
        assert_eq!(f.error, "Unavailable");
        assert!(f.receive(Ok(
            json!({"ok":true,"active":{"provider":"9router","model":f.selected}})
        )));
        assert_eq!(f.status["active"]["model"], f.selected);
    }
    #[test]
    fn can_select_a_different_route_without_activating_it() {
        for width in [460., 1180.] {
            let mut s = State::default();
            preview(&mut s);
            s.animations = false;
            s.brain_ui.dev = true;
            let mut rt = rune::Runtime::new(s, view, (width, 1100.), rune::Env::new(true, 1.));
            rt.frame(0.);
            for key in [
                "conversation-use",
                "conversation-row-0",
                "conversation-row-1",
                "conversation-fetch",
                "conversation-search",
            ] {
                let [x, _, w, _] = rt.presented(key).expect(key).0;
                assert!(x >= 0. && x + w <= width + 1., "{key} {x} {w}");
            }
            rt.click("conversation-row-1");
            rt.frame(0.1);
            assert_eq!(
                rt.state.conversation.selected,
                "oc/deepseek-v4.1-flash-free"
            );
            assert!(rt.state.conversation.status["active"].is_null());
        }
    }
}
