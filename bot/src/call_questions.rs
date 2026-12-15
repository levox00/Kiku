//! Narrow live-call questions, ported from `src/call-questions.js`.

use std::sync::OnceLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

fn re(pattern: &'static str) -> &'static Regex {
    static CACHE: OnceLock<std::sync::Mutex<std::collections::HashMap<&'static str, &'static Regex>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let mut cache = cache.lock().expect("regex cache");
    cache
        .entry(pattern)
        .or_insert_with(|| Box::leak(Box::new(Regex::new(pattern).expect("call-question regex"))))
}

pub fn normalize(text: &str) -> String {
    let folded: String = text.nfkc().collect::<String>().to_lowercase();
    let cleaned = re("[^\\p{L}\\p{M}\\p{N}]+").replace_all(&folded, " ");
    cleaned.trim().to_string()
}

fn strip_greeting(line: &str) -> String {
    re("^(?:hi|hey|hello|hallo|ok|okay|yo) ")
        .replace(line, "")
        .to_string()
}

/// `audio-de`, `audio-en`, `speaker-de`, `speaker-en` or empty.
pub fn call_question(text: &str, assistant: &str) -> &'static str {
    let mut line = strip_greeting(&normalize(text));
    let name = normalize(assistant);
    if !name.is_empty() {
        if let Some(rest) = line.strip_prefix(&format!("{name} ")) {
            line = strip_greeting(rest);
        } else if let Some(rest) = line.strip_suffix(&format!(" {name}")) {
            line = rest.to_string();
        }
    }
    if re("^(?:hörst du mich|kannst du mich(?: jetzt| noch)? hören|kommt mein (?:ton|mikro|mikrofon) an)$").is_match(&line) {
        return "audio-de";
    }
    if re("^(?:(?:can|do) you hear me(?: now)?|is my mic working|am i audible)$").is_match(&line) {
        return "audio-en";
    }
    if re("^wer hat (?:gerade |eben |zuletzt |als letztes )?(?:mit dir (?:gesprochen|geredet)|dich angesprochen)$").is_match(&line)
        || re("^wer hat (?:gerade|eben|als letztes|zuletzt) gesprochen$").is_match(&line)
    {
        return "speaker-de";
    }
    if re("^who (?:was (?:just )?(?:talking|speaking) to you|(?:just )?spoke to you|spoke last|just spoke)$").is_match(&line) {
        return "speaker-en";
    }
    ""
}

#[derive(Clone, Debug)]
pub struct Listener {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct CallCurrent {
    pub user_id: String,
    pub audience: String,
    pub at: f64,
}

#[derive(Clone, Debug)]
pub struct CallPrevious {
    pub user_id: String,
    pub audience: String,
    pub at: f64,
    pub heard: bool,
    pub scope: String,
}

pub struct AnswerOptions<'a> {
    pub question: &'a str,
    pub language: &'a str,
    pub current: Option<&'a CallCurrent>,
    pub previous: Option<&'a CallPrevious>,
    pub listeners: &'a [Listener],
    pub scope_for: &'a dyn Fn(&str) -> String,
    pub assistant: &'a str,
}

pub fn call_answer(options: &AnswerOptions<'_>) -> Option<String> {
    let current = options.current?;
    if options.question.is_empty() || !matches!(options.language, "auto" | "de" | "en") {
        return None;
    }
    let german = options.language == "de"
        || (options.language == "auto" && options.question.ends_with("-de"));
    if options.question.starts_with("audio-") {
        return Some(if german { "Ja, ich höre dich." } else { "Yes, I can hear you." }.to_string());
    }
    let unsure = if german {
        "Das kann ich gerade nicht sicher zuordnen."
    } else {
        "I'm not sure who spoke last."
    };
    let Some(previous) = options.previous else {
        return Some(unsure.to_string());
    };
    if !previous.heard
        || previous.audience != current.audience
        || current.at - previous.at > 90_000.0
        || previous.scope != (options.scope_for)(&previous.user_id)
    {
        return Some(unsure.to_string());
    }
    let name = options
        .listeners
        .iter()
        .find(|listener| listener.id == previous.user_id)
        .map(|listener| listener.name.clone());
    if previous.user_id == current.user_id {
        return Some(if german { "Zuletzt habe ich dich gehört." } else { "I heard you last." }.to_string());
    }
    let Some(name) = name else {
        return Some(unsure.to_string());
    };
    let valid_name = re("^[\\p{L}][\\p{L}\\p{M}0-9 _'-]{0,31}$").is_match(&name)
        && !re("\\d{6}").is_match(&name)
        && normalize(&name) != normalize(options.assistant)
        && options
            .listeners
            .iter()
            .filter(|listener| normalize(&listener.name) == normalize(&name))
            .count()
            == 1;
    if !valid_name {
        return Some(unsure.to_string());
    }
    Some(if german {
        format!("Zuletzt habe ich {name} gehört.")
    } else {
        format!("I heard {name} last.")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_german_and_english_audio_checks() {
        assert_eq!(call_question("Hey Kiku, hörst du mich?", "Kiku"), "audio-de");
        assert_eq!(call_question("Kiku, can you hear me now?", "Kiku"), "audio-en");
        assert_eq!(call_question("Wer hat gerade gesprochen?", ""), "speaker-de");
        assert_eq!(call_question("who spoke last", ""), "speaker-en");
        assert_eq!(call_question("What is the weather?", ""), "");
    }

    #[test]
    fn answers_audio_and_last_speaker() {
        let current = CallCurrent { user_id: "1".to_string(), audience: "a".to_string(), at: 1000.0 };
        let previous = CallPrevious {
            user_id: "2".to_string(),
            audience: "a".to_string(),
            at: 990.0,
            heard: true,
            scope: "g:2".to_string(),
        };
        let listeners = vec![Listener { id: "2".to_string(), name: "Alex".to_string() }];
        let scope = |user: &str| format!("g:{user}");
        let answer = call_answer(&AnswerOptions {
            question: "speaker-en",
            language: "en",
            current: Some(&current),
            previous: Some(&previous),
            listeners: &listeners,
            scope_for: &scope,
            assistant: "Kiku",
        });
        assert_eq!(answer.as_deref(), Some("I heard Alex last."));
    }
}