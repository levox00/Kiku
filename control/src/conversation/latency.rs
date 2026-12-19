use super::*;
use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

#[derive(Default)]
pub(super) struct Tests {
    active: Option<Run>,
    reports: HashMap<String, Report>,
}
struct Run {
    updates: Receiver<Result<Value, String>>,
    stop: Sender<()>,
}
#[derive(Default)]
pub(super) struct Report {
    rows: HashMap<String, Value>,
    total: usize,
    stopped: bool,
}
impl Report {
    fn record(&mut self, data: &Value) {
        self.stopped = data["stopped"] == true;
        for row in data["rows"].as_array().into_iter().flatten() {
            if let Some(model) = row["model"].as_str() {
                self.rows.insert(model.to_owned(), row.clone());
            }
        }
    }
    fn best(&self) -> Option<(&str, u64)> {
        self.rows
            .iter()
            .filter_map(|(id, v)| Some((id.as_str(), v["totalMs"].as_u64()?)))
            .min_by_key(|(id, ms)| (*ms, *id))
    }
    fn summary(&self, running: bool) -> String {
        let errors = self
            .rows
            .values()
            .filter(|row| row["error"].is_string())
            .count();
        let phase = if running {
            "Testing"
        } else if self.stopped {
            "Stopped"
        } else {
            "Complete"
        };
        let mut line = format!("{phase}  ·  {} / {}", self.rows.len(), self.total);
        if errors > 0 {
            line.push_str(&format!("  ·  {errors} failed"));
        }
        if let Some((id, ms)) = self.best() {
            line.push_str(&format!(
                "  ·  Fastest{}  {id}  ·  {ms} ms",
                if running { " so far" } else { "" }
            ));
        } else if !running {
            line.push_str("  ·  No valid replies");
        }
        line
    }
    pub(super) fn sort(&self, models: &mut [&String]) {
        models.sort_by_key(|id| match self.rows.get(id.as_str()) {
            Some(v) => v["totalMs"].as_u64().unwrap_or(u64::MAX - 1),
            None => u64::MAX,
        });
    }
    pub(super) fn label(&self, id: &str) -> Option<String> {
        let row = self.rows.get(id)?;
        if let Some(error) = row["error"].as_str() {
            return Some(error.to_owned());
        }
        let (first, total) = (row["firstMs"].as_u64()?, row["totalMs"].as_u64()?);
        Some(format!("{total} ms total  ·  {first} ms first text"))
    }
}
impl Tests {
    pub(super) fn running(&self) -> bool {
        self.active.is_some()
    }
    pub(super) fn report(&self, provider: &str) -> Option<&Report> {
        self.reports.get(provider)
    }
    pub(super) fn leave(&mut self) {
        if let Some(run) = self.active.take() {
            let _ = run.stop.send(());
            for report in self.reports.values_mut() {
                if report.rows.len() < report.total {
                    report.stopped = true;
                }
            }
        }
    }
    pub(super) fn preview(&mut self, provider: &str, rows: Value) {
        let mut report = Report {
            total: rows.as_array().unwrap().len(),
            ..Default::default()
        };
        report.record(&json!({"rows":rows}));
        self.reports.insert(provider.to_owned(), report);
    }
}
fn request(f: &Form) -> Value {
    json!({"action":"latency-start","provider":f.provider(),"query":f.search.text.trim(),
        "free":f.free,"count":f.models.iter().filter(|id|f.matches(id)).count()})
}
fn start(s: &mut State) {
    if s.brain_ui.dev || s.offline || s.joined {
        return;
    }
    let f = &mut s.conversation;
    if f.busy() || f.provider() == "local" {
        return;
    }
    let mut body = request(f);
    let total = body["count"].as_u64().unwrap_or(0) as usize;
    if total == 0 {
        return;
    }
    let (tx, updates) = mpsc::channel();
    let (stop, rx) = mpsc::channel();
    f.error.clear();
    f.latency.reports.insert(
        f.provider().to_owned(),
        Report {
            total,
            ..Default::default()
        },
    );
    f.latency.active = Some(Run { updates, stop });
    std::thread::spawn(move || {
        loop {
            let value = match bridge::conversation(&body) {
                Ok(v) if v["ok"] == true => v,
                Ok(v) => {
                    let _ = tx.send(Err(v["error"]
                        .as_str()
                        .unwrap_or("Latency test failed.")
                        .to_owned()));
                    break;
                }
                Err(_) => {
                    let _ = tx.send(Err("Lost contact with Studio. Reconnect and retry.".into()));
                    break;
                }
            };
            let running = value["running"] == true;
            let id = value["id"].clone();
            let closed = tx.send(Ok(value)).is_err();
            if !running {
                break;
            }
            if closed
                || !matches!(
                    rx.recv_timeout(Duration::from_millis(400)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                )
            {
                let _ = bridge::conversation(&json!({"action":"latency-stop","id":id}));
                break;
            }
            body = json!({"action":"latency-poll","id":id});
        }
    });
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let f = &mut s.conversation;
    let Some(run) = &f.latency.active else {
        return false;
    };
    if !f.open || s.tab != Tab::Models || s.joined || s.offline {
        f.latency.leave();
        return true;
    }
    tx.wake_after(Duration::from_millis(150));
    let provider = f.provider().to_owned();
    let mut changed = false;
    loop {
        match run.updates.try_recv() {
            Ok(Ok(value)) => {
                if let Some(report) = f.latency.reports.get_mut(&provider) {
                    report.record(&value);
                }
                changed = true;
                if value["running"] != true {
                    f.latency.active = None;
                    return true;
                }
            }
            Err(mpsc::TryRecvError::Empty) => return changed,
            other => {
                f.error = match other {
                    Ok(Err(e)) => e,
                    _ => "Latency test interrupted.".into(),
                };
                f.latency.active = None;
                f.latency.reports.remove(&provider);
                return true;
            }
        }
    }
}

pub(super) fn panel_view(s: &State, count: usize) -> El {
    let f = &s.conversation;
    let running = f.latency.running();
    let report = f.latency.report(f.provider());
    let info = if running {
        "Testing the original matches. Switching providers stops the test.".into()
    } else if s.joined {
        "Leave the call to test latency.".into()
    } else if s.offline {
        "Reconnect to Studio to test latency.".into()
    } else {
        if count == 1 {
            "1 short request. Charges may apply.".into()
        } else {
            format!("{count} short requests across all matches. Charges may apply.")
        }
    };
    let button = if running {
        model_action_button(s, "latency-stop", "Stop test", true, |s| {
            s.conversation.latency.leave()
        })
    } else {
        model_action_button(
            s,
            "latency-start",
            "Test latency",
            count > 0 && !s.offline && !s.joined && !f.busy(),
            start,
        )
    };
    let mut panel = col()
        .w_full()
        .gap(6.)
        .padding(10.)
        .radius(8.)
        .fill(panel())
        .border(1., line())
        .child(
            row()
                .w_full()
                .center_y()
                .gap(10.)
                .child(button)
                .child(el().grow(1.).min_w(0.).child(note(info, muted()))),
        );
    if let Some(report) = report {
        panel = panel.child(
            note(report.summary(running), ink())
                .key("latency-result")
                .role("status"),
        );
    }
    for (other, label) in API_PROVIDERS {
        if other != f.provider()
            && let Some((id, ms)) = f.latency.report(other).and_then(Report::best)
        {
            panel = panel.child(note(
                format!("Last {label} best  ·  {id}  ·  {ms} ms"),
                muted(),
            ));
        }
    }
    panel
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranking_ignores_errors_and_does_not_change_any_task() {
        let mut f = Form::default();
        f.provider = "openrouter".into();
        f.tasks = [false, true, false];
        f.models = ["unknown", "invalid", "slow:free", "fast:free"]
            .map(str::to_string)
            .to_vec();
        f.free = true;
        f.search = TextEdit::new("  FREE  ");
        f.choose("slow:free".to_string());
        assert_eq!(
            request(&f),
            json!({"action":"latency-start","provider":"openrouter","query":"FREE","free":true,"count":2})
        );
        let before = f.request("use");
        f.latency.preview(
            "openrouter",
            json!([
                {"model":"invalid","error":"HTTP 429"},
                {"model":"slow:free","totalMs":880,"firstMs":2},
                {"model":"fast:free","totalMs":350,"firstMs":173}
            ]),
        );
        let report = f.latency.report("openrouter").unwrap();
        let mut rows: Vec<_> = f.models.iter().collect();
        report.sort(&mut rows);
        assert_eq!(
            rows.iter().map(|x| x.as_str()).collect::<Vec<_>>(),
            ["fast:free", "slow:free", "invalid", "unknown"]
        );
        assert_eq!(report.best(), Some(("fast:free", 350)));
        assert!(report.summary(false).contains("1 failed"));
        assert!(f.latency.report("9router").is_none());
        assert_eq!(before, f.request("use"));
    }

    #[test]
    fn opencode_latency_requests_preserve_the_provider_and_filter() {
        let mut f = Form::default();
        f.provider = "opencode".into();
        f.models = vec!["a/demo".into(), "b/demo".into()];
        f.search = TextEdit::new("a/");
        assert_eq!(
            request(&f),
            json!({"action":"latency-start","provider":"opencode","query":"a/","free":false,"count":1})
        );
    }

    #[test]
    fn cancelling_keeps_partial_results_and_signals_worker() {
        let mut tests = Tests::default();
        let (_, updates) = mpsc::channel();
        let (stop, rx) = mpsc::channel();
        tests.active = Some(Run { updates, stop });
        tests.reports.insert(
            "9router".into(),
            Report {
                total: 5,
                ..Default::default()
            },
        );
        tests.leave();
        assert_eq!(rx.try_recv(), Ok(()));
        assert!(!tests.running());
        let report = tests.report("9router").unwrap();
        assert!(report.stopped);
        assert!(report.summary(false).contains("No valid replies"));
    }

    #[test]
    fn picker_shows_ranking_and_preserves_task_on_selecting_a_result() {
        for width in [455., 1200.] {
            let mut s = State::default();
            preview(&mut s);
            s.brain_ui.dev = true;
            s.animations = false;
            let targets = s.conversation.targets();
            let mut rt = rune::Runtime::new(s, view, (width, 1550.), rune::Env::new(true, 1.));
            rt.frame(0.);
            rt.frame(0.2);
            for key in ["latency-start", "latency-result", "conversation-row-0"] {
                let [x, _, w, _] = rt.presented(key).expect(key).0;
                assert!(x >= 0. && w > 0. && x + w <= width + 1.);
            }
            rt.click("conversation-row-2");
            rt.frame(0.4);
            assert_eq!(
                rt.state.conversation.selected,
                "cl/deepseek/deepseek-v4-pro"
            );
            assert_eq!(rt.state.conversation.targets(), targets);
        }
    }
}
