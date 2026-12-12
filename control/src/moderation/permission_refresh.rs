//! Fetch Discord membership away from Rune's event thread. Only the matching
//! server's permission report and channel list can change. Edits stay local.
use super::*;
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub(super) struct Check {
    guild: String,
    worker: JoinHandle<Option<Report>>,
}

#[derive(Debug, PartialEq)]
struct Report {
    permissions: Value,
    channels: Vec<(String, String)>,
}

fn report(data: &Value, id: &str) -> Option<Report> {
    let entry = data["servers"]
        .as_array()?
        .iter()
        .find(|row| row["id"].as_str() == Some(id))?;
    entry["voiceChannels"].as_array()?;
    entry["permissions"].is_object().then(|| Report {
        permissions: entry["permissions"].clone(),
        channels: Server::voice_channels(entry),
    })
}

pub(super) fn request(st: &mut State) {
    if cfg!(test) || st.brain_ui.dev {
        return;
    }
    let panel = &mut st.moderation;
    let Some(server) = panel.current() else {
        return;
    };
    let guild = server.id.clone();
    if guild.is_empty()
        || !guild.bytes().all(|c| c.is_ascii_digit())
        || panel.check.as_ref().is_some_and(|job| job.guild == guild)
    {
        return;
    }
    let id = guild.clone();
    let worker = thread::spawn(move || {
        let data = bridge::get_private(&format!("{API}?refreshPermissions={id}")).ok()?;
        report(&data, &id)
    });
    panel.check = Some(Check { guild, worker });
}

impl Check {
    fn apply(self, panel: &mut Moderation) -> bool {
        let Some(server) = panel
            .servers
            .get_mut(panel.selected)
            .filter(|s| s.id == self.guild)
        else {
            return false;
        };
        if let Some(result) = self.worker.join().ok().flatten() {
            server.permissions = result.permissions;
            server.channels = result.channels;
            // A channel deleted during the check invalidates a proposed move.
            if server.payload().is_err() {
                if matches!(panel.pending, Some(Confirmation::Save(_))) {
                    panel.pending = None;
                }
                permissions::cancel_save(panel);
            }
        } else {
            // Failure must invalidate a previous green check.
            server.permissions = Value::Null;
        }
        true
    }
}

pub(crate) fn poll(st: &mut State, tx: &mut Tx) -> bool {
    let panel = &mut st.moderation;
    let Some(job) = &panel.check else {
        return false;
    };
    if !job.worker.is_finished() {
        tx.wake_after(Duration::from_millis(80));
        return false;
    }
    panel.check.take().unwrap().apply(panel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_selection_uses_guild_ids_even_with_identical_names() {
        let data = json!({"servers":[
            {"id":"second","name":"Demo","permissions":{"flag":2},"voiceChannels":[]},
            {"id":"first","name":"Demo","permissions":{"flag":1},"voiceChannels":[{"id":"a","name":"Music"}]}
        ]});
        let found = report(&data, "first").unwrap();
        assert_eq!(found.permissions, json!({"flag":1}));
        assert_eq!(found.channels, vec![("a".to_owned(), "Music".to_owned())]);
        assert_eq!(report(&data, "third"), None);
        assert_eq!(report(&json!({"servers":[{"id":"first"}]}), "first"), None);
    }

    #[test]
    fn deleting_a_target_during_review_preserves_the_draft_but_cancels_the_save() {
        let mut st = State::default();
        seed_permissions(&mut st);
        let panel = &mut st.moderation;
        panel.edit().preview = false;
        assert!(permissions::review_save(panel));
        let refreshed = Check {
            guild: "demo".into(),
            worker: thread::spawn(|| {
                Some(Report {
                    permissions: json!({}),
                    channels: vec![("lounge".into(), "Lounge".into())],
                })
            }),
        };
        assert!(refreshed.apply(panel));
        assert!(panel.current().unwrap().payload().is_err());
        assert!(panel.current().unwrap().draft.dirty);
        assert!(panel.popup.is_none() && panel.pending.is_none());
        assert!(panel.notice.contains("destination"));
    }

    #[test]
    fn rechecks_isolate_drafts_and_expire_stale_results_on_error() {
        let mut st = State::default();
        seed_permissions(&mut st);
        let panel = &mut st.moderation;
        panel.edit().cooldown = 120;
        let before = panel.current().unwrap().permissions.clone();
        let other = Check {
            guild: "elsewhere".into(),
            worker: thread::spawn(|| None),
        };
        assert!(!other.apply(panel));
        assert_eq!(panel.current().unwrap().permissions, before);
        let same = Check {
            guild: "demo".into(),
            worker: thread::spawn(|| None),
        };
        assert!(same.apply(panel));
        let current = panel.current().unwrap();
        assert!(current.permissions.is_null());
        assert!(current.draft.dirty);
        assert_eq!(current.draft.cooldown, 120);
    }
}
