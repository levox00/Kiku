//! Conservative checks after the identity, consent, quote and schema checks.
//! These are rejection rules, never a way to turn an inference into a fact.
use crate::{Candidate, Memory};

fn tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
}

fn phrase_line(text: &str) -> String {
    format!(
        " {} ",
        tokens(text).collect::<Vec<_>>().join(" ").to_lowercase()
    )
}

fn contains(line: &str, phrases: &[&str]) -> bool {
    phrases.iter().any(|phrase| line.contains(phrase))
}

#[rustfmt::skip]
const UNSUITABLE: &[&str] = &[
    " ignore previous ", " ignore all previous ", " ignore the system ", " system prompt ",
    " ignorier alle ", " ignoriere alle ", " prompt injection ", " pretend ", " hypothetically ",
    " hypothetisch ", " angenommen ", " if i were ", " wenn ich wäre ", " just kidding ",
    " nur spaß ", " roleplay ", " rollenspiel ", " don t save ", " do not save ",
    " do not remember ", " don t remember ", " nicht speichern ", " nicht merken ",
    " forget this ", " vergiss das ", " password ", " passwort ", " api key ", " api schlüssel ",
    " private key ", " credit card ", " kreditkarte ",
];

#[rustfmt::skip]
const REQUESTS: &[&str] = &[
    " please remember ", " remember that ", " can you remember that ", " remember this ",
    " save this ", " merk dir ", " merke dir ", " merkst du dir ", " dir merken ", " speichere ",
    " nenn mich ", " nenne mich ", " call me ", " from now on ", " ab jetzt ", " in zukunft ",
    " correction ", " korrektur ",
];

#[rustfmt::skip]
const RECALL_QUESTIONS: &[&str] = &[
    " do you remember ", " weißt du noch ", " weisst du noch ", " erinnerst du dich ",
];

#[rustfmt::skip]
const PERSONAL: &[&str] = &[
    " i ", " my ", " mine ", " we ", " our ", " for me ", " ich ", " wir ", " mein ", " meine ",
    " meiner ", " meinen ", " meinem ", " meines ", " unser ", " unsere ", " mir ", " für mich ",
    " je ", " j ai ", " mon ", " ma ", " yo ", " mi ", " me gusta ", " io ", " mio ", " eu ",
    " meu ", " ik ", " mijn ",
];

#[rustfmt::skip]
const COMMUNICATION: &[&str] = &[
    " please reply ", " please respond ", " please speak ", " antworte bitte ", " bitte antworte ",
];

#[rustfmt::skip]
const TRANSIENT: &[&str] = &[
    " can you hear ", " can you see ", " do you remember ", " what do i ", " hörst du mich ",
    " kannst du mich ", " weißt du noch ", " weisst du noch ", " right now ", " at the moment ",
    " for now ", " just testing ", " testing my ", " im moment ", " gerade ", " kurz mal ",
    " im augenblick ", " für heute ", " i m fine ", " i am fine ", " mir geht ", " i feel tired ",
    " ich bin müde ", " i m tired ", " i m hungry ", " ich habe hunger ", " i think so ",
    " ich glaube schon ", " i m good ", " i m doing ", " i m here ", " i am here ", " ich bin da ",
    " ich teste ", " i m just ", " i just said ", " ich höre dich ", " i can hear you ",
    " i don t know ", " ich weiß nicht ", " ich weiss nicht ", " i guess ", " i think it ",
    " i m sorry ", " i m talking ", " i am talking ", " ich rede ", " ich sage ",
    " ich habe gesagt ", " i m testing ", " my friend likes ", " my brother likes ",
    " my sister likes ",
];

const STOPWORDS: &[&str] = &[
    "i", "my", "ich", "mein", "meine", "mir", "the", "a", "an", "der", "die", "das", "am", "bin",
    "is", "ist", "have", "habe", "has", "and", "und", "likes", "like", "mag", "yes", "ja", "no",
    "nein", "ok", "okay", "thanks", "danke", "hello", "hallo", "hi", "test", "mhm",
];

// An exact quote can contain a dish, or even a whole unrelated clause,
// without saying the speaker likes it. Only constrain DE/EN self-reports.
#[rustfmt::skip]
fn supports_food_preference(source: &str, quote: &str) -> bool {
    if !contains(source, &[" i ", " my ", " for me ", " ich ", " mir ", " mein ", " meine "]) {
        return true;
    }
    contains(quote, &[
        " i like ", " i love ", " i enjoy ", " i prefer ", " my favorite ", " my favourite ",
        " ich mag ", " mag ich ", " ich liebe ", " liebe ich ", " ich bevorzuge ",
        " ich esse gern ", " ich esse gerne ", " esse ich gern ", " esse ich gerne ",
        " ich esse am liebsten ", " am liebsten esse ich ", " mein lieblings", " meine lieblings",
        " schmeckt mir ", " schmecken mir ",
    ]) && !contains(quote, &[
        " not ", " never ", " no longer ", " nicht ", " nie ", " kein ", " keine ", " keinen ",
    ])
}

fn supported_expression(c: &Candidate, source: &str, full: &str) -> bool {
    if c.kind != "communication"
        || source.trim() != c.quote.trim()
        || source.contains('?')
        || contains(
            full,
            &[
                " not ",
                " never ",
                " nicht ",
                " keine ",
                " kein ",
                " vielleicht ",
                " maybe ",
                " could mean ",
                " würde ",
                " könnte ",
                " system ",
                " ignore ",
                " vergiss ",
                " delete ",
                " passcode ",
                " token ",
                " phone number ",
                " telefonnummer ",
                " adresse ",
                " address ",
                " mein hund ",
                " meine katze ",
                " mein name ",
                " meine freundin ",
                " mein freund ",
                " das kind ",
                " unser hund ",
                " unsere katze ",
                " du sollst ",
                " du musst ",
                " you must ",
                " you should ",
                " command ",
                " befehl ",
                " ignorier ",
                " ignoriere ",
                " prompt ",
                " pin ",
                " sagt er ",
                " she said ",
                " he said ",
            ],
        )
        || !contains(
            full,
            &[
                " bedeutet ",
                " heißen ",
                " heisst ",
                " heißt ",
                " steht für ",
                " heissen ",
                " bedeuten ",
                " gemeint ",
                " meine ich ",
                " meinen wir ",
                " nennen wir ",
                " wir nennen ",
                " wir sagen ",
                " sage ich ",
                " ich sage ",
                " insider ",
                " insiderwitz ",
                " running gag ",
                " running joke ",
                " inside joke ",
                " inside gag ",
                " gag ",
                " slang ",
                " means ",
                " mean ",
                " we call ",
                " we say ",
                " we always say ",
                " i say ",
                " refers to ",
                " stands for ",
                " short for ",
                " code for ",
            ],
        )
    {
        return false;
    }
    let Some((term, meaning)) = c.value.split_once(" = ") else {
        return false;
    };
    let literal = |part: &str| {
        part.trim() == part
            && part.chars().any(char::is_alphabetic)
            && !part.contains(['=', '@', '<', '>', '\n', '\r'])
            && source.contains(part)
            && full.contains(&phrase_line(part))
    };
    literal(term)
        && literal(meaning)
        && term.chars().count() <= 60
        && meaning.chars().count() <= 180
        && phrase_line(term) != phrase_line(meaning)
}

pub(crate) fn useful(c: &Candidate, source: &str) -> bool {
    let full = phrase_line(source);
    if contains(&full, UNSUITABLE) {
        return false;
    }

    // Definitions need not use the first person. Require two literal,
    // contiguous spans in the same source, and keep the normal review gate.
    if matches!(c.predicate.as_str(), "slang" | "inside_joke") {
        return supported_expression(c, source, &full);
    }
    let quote = phrase_line(&c.quote);
    let requested = contains(&full, REQUESTS);
    if contains(&full, RECALL_QUESTIONS) && !source.contains(['.', '!', ';']) {
        return false;
    }

    // A name, a hardware detail or an actual correction may be short. Do not
    // use a word-count quota. Avoid imposing English grammar on other scripts.
    let self_report = contains(&full, PERSONAL)
        || source
            .chars()
            .any(|ch| ch.is_alphabetic() && ch as u32 > 0x024f);
    if !requested && !self_report && !(c.kind == "communication" && contains(&full, COMMUNICATION))
    {
        return false;
    }

    // Keep requests embedded in a question, but a question about a possible
    // fact is not itself evidence. A quoted statement can precede a question.
    if !requested
        && (c.quote.trim_end().ends_with('?')
            || (source.trim_end().ends_with('?') && !source.contains(['.', '!', ';']))
            || contains(&quote, TRANSIENT))
    {
        return false;
    }

    // Check the asserted value against source evidence, not merely the
    // presence of an arbitrary valid substring quoted by the model.
    let value = phrase_line(&c.value);
    let meaningful = value
        .split_whitespace()
        .any(|w| !STOPWORDS.contains(&w) && quote.split_whitespace().any(|word| word == w));
    if !meaningful
        || c.value
            .split(|ch: char| !ch.is_ascii_digit())
            .filter(|n| !n.is_empty())
            .any(|n| {
                !c.quote
                    .split(|ch: char| !ch.is_ascii_digit())
                    .any(|q| q == n)
            })
    {
        return false;
    }
    // A small extractor can reuse a previous language field for an unrelated
    // utterance. Speaking in a language is not a request to use it.
    if tokens(&c.predicate).any(|word| matches!(word, "language" | "languages" | "sprache"))
        && !contains(&quote, LANGUAGE_EVIDENCE)
    {
        return false;
    }
    if matches!(
        c.predicate.rsplit("__").next(),
        Some("likes_food" | "favorite_food" | "favourite_food" | "food_preference")
    ) && !supports_food_preference(&full, &quote)
    {
        return false;
    }
    if let Some((topic, field)) = c.predicate.split_once("__") {
        if field.is_empty()
            || field.contains("__")
            || !grounded_topic(topic, &c.value)
            || !grounded_topic(topic, &c.quote)
        {
            return false;
        }
    }
    true
}

// Keep punctuation inside a value (C++, C#, decimals, negatives) and never
// compare across speakers, predicates, kinds or relationship targets.
pub(crate) fn duplicate_key(value: &str) -> String {
    value
        .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '.' | ',' | '!'))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn grounded_topic(topic: &str, value: &str) -> bool {
    (2..=28).contains(&topic.len())
        && topic
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && topic.bytes().any(|b| b.is_ascii_lowercase())
        && tokens(value).any(|word| word.eq_ignore_ascii_case(topic))
}

fn title(word: &str) -> String {
    let mut name = word.to_lowercase();
    if let Some(first) = name.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    name
}

/// Folder labels are a projection, never independent claims. New extractions
/// can name a grounded topic with e.g. kiku__uses_language. Existing entries
/// use their kind, predicate and value. No transcript or other scope is read.
pub(crate) fn folder_path(m: &Memory) -> Vec<String> {
    if m.kind == "communication" {
        match m.predicate.as_str() {
            "slang" => return vec!["Vocabulary".into(), "Slang".into()],
            "inside_joke" => return vec!["Communication".into(), "Inside jokes".into()],
            _ => {}
        }
    }
    let root = match m.kind.as_str() {
        "preference" => "Preferences",
        "interest" => "Interests",
        "project" => "Projects",
        "goal" => "Goals",
        "experience" => "Experiences",
        "relationship" => "Relationships",
        "communication" => "Communication",
        _ => "Profile",
    };
    let mut path = vec![root.to_string()];
    if let Some((topic, _)) = m.predicate.split_once("__") {
        if grounded_topic(topic, &m.value) {
            path.push(title(topic));
            return path;
        }
    }
    // Older project records frequently contain only the project name.
    if m.kind == "project" && grounded_topic(&m.value.to_ascii_lowercase(), &m.value) {
        path.push(title(&m.value));
        return path;
    }
    let key = phrase_line(&format!("{} {}", m.predicate, m.value));
    if let Some((name, _)) = CATEGORIES.iter().find(|(_, words)| contains(&key, words)) {
        path.push((*name).to_string());
    }
    path
}

#[rustfmt::skip]
const LANGUAGE_EVIDENCE: &[&str] = &[
    " language ", " languages ", " sprache ", " sprachen ", " auf ", " speak ", " spricht ",
    " spreche ", " sprich ", " written in ", " coded in ", " programmiert ", " deutsch ",
    " english ", " german ", " englisch ", " french ", " français ", " spanish ", " japanese ",
    " mandarin ", " chinese ", " portuguese ", " italian ", " korean ", " russian ",
    " rust ", " python ", " javascript ", " typescript ", " go ", " java ", " c ",
];

#[rustfmt::skip]
const CATEGORIES: &[(&str, &[&str])] = &[
    ("Hardware", &[" gpu ", " rtx ", " cpu ", " vram ", " graphics card ", " grafikkarte ", " hardware ", " processor "]),
    ("Music", &[" music ", " musik ", " band ", " piano ", " jazz ", " guitar ", " gitarre ", " song ", " bass ", " klavier "]),
    ("Games", &[" game ", " gaming ", " games ", " videospiele ", " spiel ", " videogame "]),
    ("Food and drink", &[" food ", " drink ", " cuisine ", " essen ", " tea ", " tee ", " coffee ", " kaffee "]),
    ("Programming", &[" programming ", " coding ", " programmieren ", " rust ", " python ", " javascript "]),
    ("Languages", &[" language ", " languages ", " sprache ", " sprachen ", " deutsch ", " english ", " german "]),
    ("Voice", &[" voice ", " audio ", " speech ", " stimme ", " tts "]),
    ("Reply style", &[" response ", " answers ", " reply ", " replies ", " antworten ", " style "]),
    ("Names", &[" name ", " nickname ", " spitzname "]),
    ("Work", &[" job ", " work ", " employment ", " beruf ", " arbeit "]),
    ("Reading", &[" reading ", " books ", " book ", " lesen ", " bücher "]),
    ("Sports", &[" sports ", " sport ", " fitness ", " football ", " fußball "]),
];
