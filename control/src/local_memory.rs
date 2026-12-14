//! Private microphone memory follows the saved owner. A Discord server's
//! consent policy remains authoritative whenever the host maps a real member.
use super::*;
use serde_json::{Value, json};

const ENDPOINT: &str = "/api/brain/local-memory";

#[derive(Default)]
pub(super) struct Memory {
    status: Value,
    notice: String,
}

impl Memory {
    pub(super) fn receive(&mut self, response: &Value) {
        let next = &response["localMemory"];
        if self.status["userId"] != next["userId"] {
            self.notice.clear();
        }
        self.status = next.clone();
    }
}

pub(super) fn refresh(s: &mut State) {
    if !s.brain_ui.dev
        && s.tab == Tab::Settings
        && s.settings_section == SettingsSection::Connection
    {
        let response = bridge::get_private(ENDPOINT).unwrap_or_default();
        s.local_memory.receive(&response);
    }
}

// Recheck the exact ID and current state when the click arrives. Never send
// an opt-in while an ID is being edited, saving, or belongs to an older call.
fn action(s: &State) -> Option<(&str, bool)> {
    let status = &s.local_memory.status;
    let owner = status["userId"].as_str()?;
    let enabled = status["enabled"].as_bool()?;
    (status["available"] == true
        && !s.offline
        && owner == s.target_saved
        && owner == s.target_user.text.trim()
        && (owner.is_empty() || valid_discord_id(owner)))
    .then_some((owner, enabled))
}

fn save(s: &mut State, owner: &str, enabled: bool) {
    if s.brain_ui.dev || action(s) != Some((owner, enabled)) {
        return;
    }
    let body = json!({"userId":owner,"enabled":!enabled});
    match bridge::post(ENDPOINT, &body) {
        Ok(v)
            if v["ok"] == true
                && v["localMemory"]["userId"] == owner
                && v["localMemory"]["enabled"] == !enabled =>
        {
            s.local_memory.receive(&v);
            s.local_memory.notice = v["localMemory"]["reason"].as_str().unwrap_or("").into();
        }
        _ => {
            refresh(s);
            s.local_memory.notice =
                "Could not verify the change. Check the connection and try again.".into();
        }
    }
}

pub(super) fn settings(s: &State) -> El {
    let status = &s.local_memory.status;
    let mut header = row().w_full().gap(10.).center_y().child(
        text("Local microphone memory")
            .font(type_::BODY)
            .color(ink())
            .grow(1.)
            .min_w(0.)
            .max_lines(3),
    );
    let detail = if let Some((owner, enabled)) = action(s) {
        let profile = if owner.is_empty() {
            "a private local profile".to_string()
        } else {
            format!("Discord user {owner}")
        };
        let id = owner.to_owned();
        header = header.child(switch(
            s,
            "local-memory",
            enabled,
            "Automatically save local microphone memories",
            move |st| save(st, &id, enabled),
        ));
        format!(
            "Automatically save useful details from your microphone conversations to {profile}. This setting applies only to local calls."
        )
    } else if s.target_user.text.trim() != s.target_saved {
        "Save a valid user ID or clear the field before changing memory settings.".into()
    } else {
        status["reason"]
            .as_str()
            .filter(|v| !v.is_empty())
            .unwrap_or("Local memory settings are unavailable. Check the Studio connection.")
            .into()
    };
    let mut body = col().w_full().gap(7.).child(header).child(
        text(detail)
            .font(type_::LABEL)
            .color(muted())
            .w_full()
            .max_lines(7),
    );
    if !s.local_memory.notice.is_empty() {
        body = body.child(
            text(s.local_memory.notice.clone())
                .font(type_::LABEL)
                .color(ink())
                .w_full()
                .max_lines(4),
        );
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offer_only_the_verified_owners_preference() {
        let mut s = State::default();
        s.offline = false;
        let status = |id: &str, allowed| json!({"localMemory":{"userId":id, "available":allowed, "enabled":false}});
        assert_eq!(action(&s), None);
        s.local_memory.receive(&status("", true));
        assert_eq!(action(&s), Some(("", false)));
        let id = "123456789012345678";
        s.target_user = TextEdit::new(id);
        assert_eq!(action(&s), None);
        s.target_saved = id.into();
        assert_eq!(action(&s), None);
        s.local_memory.receive(&status(id, true));
        assert_eq!(action(&s), Some((id, false)));
        s.local_memory.receive(&status(id, false));
        assert_eq!(action(&s), None);
        s.local_memory.receive(&status(id, true));
        s.offline = true;
        assert_eq!(action(&s), None);
    }

    #[test]
    fn clearing_the_owner_saves_once_after_user_input() {
        let mut s = State::default();
        s.target_saved = "123456789012345678".into();
        assert!(!target_save_due(&s, "", 2.));
        s.target_touched = true;
        assert!(!target_save_due(&s, "", 0.1));
        assert!(target_save_due(&s, "", 2.));
        s.target_failed = Some(String::new());
        assert!(!target_save_due(&s, "", 3.));
    }

    #[test]
    fn discord_managed_profiles_never_show_a_local_switch() {
        let mut s = State::default();
        s.tab = Tab::Settings;
        s.settings_section = SettingsSection::Connection;
        s.offline = false;
        s.brain_ui.dev = true;
        s.local_memory
            .receive(&json!({"localMemory":{"userId":"","available":true,"enabled":false}}));
        let mut rt = rune::Runtime::new(s, view, (420., 900.), rune::Env::new(true, 1.));
        rt.frame(0.);
        let [x, _, w, _] = rt.presented("local-memory").unwrap().0;
        assert!(x > 0. && w >= 37. && x + w <= 420.);
        rt.update(|st, _| st.local_memory.receive(&json!({"localMemory":{"userId":"","available":false,"enabled":false,"reason":"Manage personal memory with /callstatus in Discord."}})));
        rt.frame(1.);
        assert!(rt.presented("local-memory").is_none());
    }
}
