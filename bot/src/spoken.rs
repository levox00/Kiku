//! Streaming filter for model reasoning, ported from `src/spoken-reply.js`.
//!
//! Hidden blocks (`<think>`, `<analysis>`, channel tokens) are discarded no
//! matter where an SSE delta splits them. The filter is stateful so punctuation
//! and incomplete tags cannot leak into TTS, history or HTTP speech.

use std::sync::OnceLock;

use regex::Regex;

const LABELS: [&str; 8] = [
    "analysis:",
    "reasoning:",
    "thinking:",
    "thinking process:",
    "internal monologue:",
    "okay, the user ",
    "the user is asking ",
    "the user wants me to ",
];

fn tag_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            "(?i)<\\s*(/?)\\s*(think(?:ing)?|analysis|reasoning|thought|final|answer)\\b[^>]*>|<\\|channel\\|>\\s*(analysis|commentary|final)\\s*<\\|message\\|>|<\\|(?:start|end|return)\\|>(?:assistant)?",
        )
        .expect("tag regex")
    })
}

fn final_line() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new("(?i)(?:^|\\n)\\s*(?:\\*\\*)?(?:final(?: answer)?|answer|response)(?:\\*\\*)?\\s*:\\s*(?:\\*\\*)?")
            .expect("final line regex")
    })
}

fn partial_channel() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new("(?i)^<\\|(?:channel|start)\\|>[^<]*$").expect("channel regex"))
}

fn strip_leading_stars(value: &str) -> &str {
    let mut rest = value;
    for _ in 0..2 {
        if let Some(next) = rest.strip_prefix('*') {
            rest = next;
        } else {
            break;
        }
    }
    rest
}

fn tail(value: &str, count: usize) -> String {
    let total = value.chars().count();
    if total <= count {
        value.to_string()
    } else {
        value.chars().skip(total - count).collect()
    }
}

fn trim_incomplete_tag(value: &str) -> String {
    let Some(index) = value.rfind('<') else {
        return value.to_string();
    };
    if value[index..].contains('>') {
        value.to_string()
    } else {
        value[..index].to_string()
    }
}

#[derive(Debug, Default)]
pub struct SpokenReply {
    pending: String,
    hidden: i32,
    start: bool,
    pub orphan: bool,
}

impl SpokenReply {
    pub fn new() -> Self {
        Self {
            pending: String::new(),
            hidden: 0,
            start: true,
            orphan: false,
        }
    }

    pub fn push(&mut self, delta: &str, end: bool) -> String {
        self.pending.push_str(delta);
        let mut out = String::new();

        loop {
            if self.pending.is_empty() {
                break;
            }
            let token = tag_regex().find(&self.pending).map(|m| (m.start(), m.end(), m.as_str().to_string()));
            let final_match = if self.hidden != 0 {
                final_line().find(&self.pending).map(|m| (m.start(), m.end()))
            } else {
                None
            };

            if let Some((start_end, finish_end)) = final_match {
                if self.hidden == -1 && token.as_ref().is_none_or(|(start, _, _)| start_end < *start) {
                    self.pending = self.pending[finish_end..].to_string();
                    self.hidden = 0;
                    continue;
                }
            }

            let before = match &token {
                Some((start, _, _)) => self.pending[..*start].to_string(),
                None => self.pending.clone(),
            };

            if self.start && self.hidden == 0 && !before.trim().is_empty() {
                let prefix = strip_leading_stars(before.trim_start()).to_lowercase();
                if LABELS.iter().any(|label| prefix.starts_with(label)) {
                    self.hidden = -1;
                    self.start = false;
                    continue;
                }
                if !end
                    && token.is_none()
                    && LABELS.iter().any(|label| label.starts_with(&prefix))
                {
                    break;
                }
                self.start = false;
            }

            let Some((_token_start, token_end, token_text)) = token else {
                if !end && self.hidden == 0 {
                    let channel_at = before.rfind("<|channel|>");
                    let partial = channel_at.or_else(|| before.rfind('<'));
                    if let Some(partial) = partial {
                        let suffix = &before[partial..];
                        if channel_at.is_some()
                            || !suffix.contains('>')
                            || partial_channel().is_match(suffix)
                        {
                            out.push_str(&before[..partial]);
                            self.pending = before[partial..].to_string();
                            break;
                        }
                    }
                }
                if self.hidden == 0 {
                    if end {
                        let trimmed = trim_incomplete_tag(&before);
                        out.push_str(&trimmed);
                    } else {
                        out.push_str(&before);
                    }
                } else if !end {
                    self.pending = tail(&before, 256);
                    break;
                }
                self.pending.clear();
                break;
            };

            let captures = tag_regex()
                .captures(&self.pending)
                .expect("token must capture");
            let close = captures.get(1).is_some_and(|group| !group.as_str().is_empty());
            let name = captures.get(2).map(|group| group.as_str().to_string());
            let channel = captures.get(3).map(|group| group.as_str().to_lowercase());

            if close
                && self.hidden == 0
                && name
                    .as_deref()
                    .is_some_and(|name| matches!(name.to_lowercase().as_str(), "think" | "thinking" | "analysis" | "reasoning" | "thought"))
            {
                self.orphan = true;
                out.clear();
            } else if self.hidden == 0 {
                out.push_str(&before);
            }

            if token_text.starts_with("<|start|>") {
                self.hidden = -1;
            }
            if let Some(channel) = channel {
                self.hidden = if channel == "final" { 0 } else { -1 };
            } else if let Some(name) = name {
                if matches!(name.to_lowercase().as_str(), "final" | "answer") {
                    if self.hidden < 0 {
                        self.hidden = 0;
                    }
                } else if close {
                    self.hidden = (self.hidden - 1).max(0);
                } else {
                    self.hidden = self.hidden.max(0) + 1;
                }
            }

            self.pending = self.pending[token_end..].to_string();
        }

        out
    }
}

pub fn spoken_reply(text: &str, strict: bool) -> String {
    let mut filter = SpokenReply::new();
    let result = filter.push(text, true);
    let result = result.trim().to_string();
    if strict && filter.orphan {
        String::new()
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_reasoning_stays_silent_at_every_split() {
        let cases = [
            ("<think>One. Two. Three!</think>Ready.", "Ready."),
            ("Hello.<analysis>Hidden.</analysis> Done.", "Hello. Done."),
            ("<thinking>Unfinished sentence.", ""),
            ("<think>One.<reasoning>Two.</reasoning>Three.</think>Four.", "Four."),
            (
                "<|start|>assistant<|channel|>analysis<|message|>Secret.<|end|><|start|>assistant<|channel|>final<|message|>Hi!<|return|>",
                "Hi!",
            ),
            ("Thinking process: Need context.\nFinal answer: Yes.", "Yes."),
            ("Okay, the user is asking for help.</think>Yes.", "Yes."),
            ("I think we should go.", "I think we should go."),
            ("What are you thinking?", "What are you thinking?"),
        ];
        for (input, expected) in cases {
            assert_eq!(spoken_reply(input, false), expected, "whole input {input}");
            let positions: Vec<usize> = input
                .char_indices()
                .map(|(index, _)| index)
                .chain(std::iter::once(input.len()))
                .collect();
            for position in positions {
                let mut filter = SpokenReply::new();
                let mut result = filter.push(&input[..position], false);
                result.push_str(&filter.push(&input[position..], false));
                result.push_str(&filter.push("", true));
                assert_eq!(result.trim(), expected, "boundary {position} {input}");
            }
            let mut filter = SpokenReply::new();
            let mut streamed = String::new();
            for character in input.chars() {
                streamed.push_str(&filter.push(&character.to_string(), false));
            }
            streamed.push_str(&filter.push("", true));
            assert_eq!(streamed.trim(), expected, "char stream {input}");
        }
    }
}