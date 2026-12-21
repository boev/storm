//! A pause is a recognition boundary, never permission to send.
pub(crate) struct Turn<'a> {
    wake: &'a str,
    close: &'a str,
    remaining: Option<&'a str>,
    body: Option<String>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Progress {
    Waiting,
    Missed,
    Listening,
    Cancelled,
    Question(String),
}

fn punctuation(c: char) -> bool {
    c.is_whitespace() || ",.!?:;".contains(c)
}

fn same(left: &str, right: &str) -> bool {
    if left.is_ascii() && right.is_ascii() {
        left.eq_ignore_ascii_case(right)
    } else {
        left.chars()
            .flat_map(char::to_lowercase)
            .eq(right.chars().flat_map(char::to_lowercase))
    }
}

enum Start<'t, 'p> {
    Full(&'t str),
    Partial(&'p str),
    None,
}

fn first_word(text: &str) -> (&str, &str) {
    let (word, rest) = text.split_at(text.find(punctuation).unwrap_or(text.len()));
    (word, rest.trim_start_matches(punctuation))
}

// Match a whole word by its consonants. Allow vowel changes, doubled letters,
// voiced consonants and a dropped R or final nasal without fuzzy-matching the body.
fn sounds_like_storm(word: &str, loose: bool) -> bool {
    if !(3..=8).contains(&word.len()) || !word.starts_with(['s', 'S', 'z', 'Z']) {
        return false;
    }
    let mut key = [0; 8];
    let mut len = 0;
    for b in word.bytes() {
        let sound = match b.to_ascii_lowercase() {
            b'a' | b'e' | b'i' | b'o' | b'u' | b'y' => continue,
            b'z' => b's',
            b'd' => b't',
            b'n' => b'm',
            c => c,
        };
        if len == 0 || key[len - 1] != sound {
            key[len] = sound;
            len += 1;
        }
    }
    matches!(&key[..len], b"strm" | b"swrm")
        || word.eq_ignore_ascii_case("strong")
        || (loose && matches!(&key[..len], b"str" | b"stm"))
}

fn storm_word(text: &str, loose: bool) -> Start<'_, 'static> {
    let (word, rest) = first_word(text);
    if sounds_like_storm(word, loose) {
        Start::Full(rest)
    } else {
        Start::None
    }
}

fn wake<'t, 'p>(text: &'t str, phrase: &'p str, opening: bool) -> Start<'t, 'p> {
    if !phrase.eq_ignore_ascii_case("Hey Storm") {
        return prefix(text, phrase);
    }
    let (first, rest) = first_word(text);
    let onset = first.find(['s', 'S', 'z', 'Z']).unwrap_or(first.len());
    let (greeting, joined) = first.split_at(onset);
    let greeting = greeting.strip_suffix('-').unwrap_or(greeting);
    if ![
        "hey", "hay", "hei", "hai", "hi", "ey", "ay", "ha", "hail", "he", "aye", "heyy",
    ]
    .iter()
    .any(|sound| greeting.eq_ignore_ascii_case(sound))
    {
        return Start::None;
    }
    if !joined.is_empty() {
        // Never split ordinary words such as “history” into “hi” + “story”.
        return storm_word(&text[onset..], false);
    }
    if rest.is_empty() {
        return Start::Partial("Storm");
    }
    storm_word(rest, opening)
}

fn prefix<'t, 'p>(mut text: &'t str, mut phrase: &'p str) -> Start<'t, 'p> {
    while !phrase.is_empty() {
        if text.is_empty() {
            return Start::Partial(phrase);
        }
        let (expected, remaining) = phrase.split_once(' ').unwrap_or((phrase, ""));
        let (word, rest) = first_word(text);
        if !same(word, expected) {
            return Start::None;
        }
        text = rest;
        phrase = remaining;
    }
    Start::Full(text)
}

fn word_starts(text: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(text), |tail| {
        let (_, rest) = tail.split_once(punctuation)?;
        Some(rest.trim_start_matches(punctuation))
    })
}

fn contains_wake(text: &str, phrase: &str) -> bool {
    word_starts(text).any(|tail| matches!(wake(tail, phrase, true), Start::Full(_)))
}

fn close<'a>(mut text: &'a str, phrase: &str) -> Option<&'a str> {
    text = text.trim_end_matches(punctuation);
    for expected in phrase.split_whitespace().rev() {
        let (rest, word) = text.rsplit_once(punctuation).unwrap_or(("", text));
        if !same(word, expected) {
            return None;
        }
        text = rest.trim_end_matches(punctuation);
    }
    Some(text)
}

pub(crate) fn valid_language(language: &str) -> bool {
    matches!(
        language,
        "en" | "auto" | "de" | "bg" | "es" | "fr" | "it" | "pt"
    )
}

pub(crate) fn valid_microphone(target: &str) -> bool {
    target.len() <= 128
        && target
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && target
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

pub(crate) fn validate(wake: &str, close: &str) -> Result<(), &'static str> {
    for phrase in [wake, close] {
        if phrase.chars().count() > 64
            || !phrase
                .split(' ')
                .all(|word| !word.is_empty() && word.chars().all(char::is_alphanumeric))
        {
            return Err(
                "Voice phrases need 1–64 letters or digits with single spaces between words",
            );
        }
        if phrase.split(' ').any(|word| same(word, "cancel")) {
            return Err("Cancel is reserved for discarding voice messages");
        }
    }
    if contains_wake(close, wake) || contains_wake(wake, close) {
        return Err("Neither voice phrase can contain the other");
    }
    // Starting a fresh wake after a pause must never complete an old message.
    if word_starts(close).any(|tail| matches!(self::wake(tail, wake, true), Start::Partial(_))) {
        return Err("The closing phrase cannot end with the start of the wake phrase");
    }
    Ok(())
}

impl<'a> Turn<'a> {
    pub(crate) fn new(wake: &'a str, close: &'a str) -> Self {
        Self {
            wake,
            close,
            remaining: None,
            body: None,
        }
    }

    pub(crate) fn hear(&mut self, phrase: &str) -> Progress {
        let phrase = phrase.trim();
        // Across pauses remember only the remaining configured words, never ambient speech.
        // An approximate greeting may open a turn, never silently replace its body.
        let opening = self.body.is_none();
        let mut start = wake(phrase, self.wake, opening);
        if let Some(remaining) = self.remaining.take() {
            if !matches!(start, Start::Full(_)) {
                let continuation = if self.wake.eq_ignore_ascii_case("Hey Storm") {
                    storm_word(phrase, opening)
                } else {
                    prefix(phrase, remaining)
                };
                if !matches!(continuation, Start::None) {
                    start = continuation;
                }
            }
        }
        if let Start::Partial(remaining) = start {
            self.remaining = Some(remaining);
        }
        // A new wake at a phrase boundary supersedes an unfinished turn. A wake
        // inside a phrase remains ambiguous and must never submit either part.
        let previous = self.body.take();
        let (mut body, next) = if let Start::Full(rest) = start {
            (String::new(), rest)
        } else if let Some(body) = previous {
            (body, phrase)
        } else {
            return if close(phrase, self.close).is_some() {
                Progress::Missed
            } else {
                Progress::Waiting
            };
        };
        if !body.is_empty() && !next.is_empty() {
            body.push(' ');
        }
        body.push_str(next);
        if body.len() > 4096
            || same(body.trim_matches(punctuation), "cancel")
            || same(next.trim_matches(punctuation), "cancel")
            || contains_wake(&body, self.wake)
        {
            self.remaining = None;
            return Progress::Cancelled;
        }
        if let Some(question) = close(&body, self.close) {
            self.remaining = None;
            if !question.chars().any(char::is_alphanumeric)
                || question
                    .rsplit(punctuation)
                    .next()
                    .is_some_and(|last| same(last, "cancel"))
                || close(question, self.close).is_some()
            {
                return Progress::Cancelled;
            }
            body.truncate(question.len());
            return Progress::Question(body);
        }
        self.body = Some(body);
        Progress::Listening
    }
}

#[cfg(test)]
mod tests {
    use super::{Progress::*, Turn};

    #[test]
    fn waits_across_pauses_and_keeps_ordinary_over() {
        let mut turn = Turn::new("Hey Storm", "Radio over");
        assert_eq!(turn.hear("outside conversation, Radio over"), Missed);
        assert_eq!(turn.hear("Hey!"), Waiting);
        assert_eq!(turn.hear("Storm, talk this over"), Listening);
        assert_eq!(turn.hear("over"), Listening);
        assert_eq!(turn.hear("and explain"), Listening);
        assert_eq!(turn.hear("Radio,"), Listening);
        assert_eq!(
            turn.hear("OVER."),
            Question("talk this over over and explain".into())
        );
        assert_eq!(turn.hear("Radio over"), Missed);
        assert_eq!(
            turn.hear("Hey, Storm! What is 2 + 2? RADIO over."),
            Question("What is 2 + 2".into())
        );
    }

    #[test]
    fn haystorm_opens_a_turn_but_waits_for_the_closing_phrase() {
        let mut turn = Turn::new("Hey Storm", "Radio over");
        assert_eq!(turn.hear("Haystorm"), Listening);
        assert_eq!(turn.hear("Can you hear me?"), Listening);
        assert_eq!(turn.hear("Radio over."), Question("Can you hear me".into()));
        assert_eq!(
            turn.hear("Haystorm again Radio over"),
            Question("again".into())
        );
        assert_eq!(turn.hear("Haystorming again Radio over"), Missed);
        assert_eq!(
            turn.hear("Hey Storm, one Haystorm two Radio over"),
            Cancelled
        );
        let mut custom = Turn::new("Hello Atlas", "Radio over");
        assert_eq!(custom.hear("Haystorm, no. Radio over"), Missed);
    }

    #[test]
    fn similar_sounds_open_only_the_default_wake_and_never_relax_the_close() {
        let mut turn = Turn::new("Hey Storm", "Radio over");
        for sound in [
            "Hay Storm",
            "Hey Stormy",
            "HeyStormy",
            "Hailstorm",
            "HEY STORME",
            "hey store",
            "hey sturm",
            "Hey, Strom",
            "Hi Storn",
            "Hey Strong",
            "hey-storm",
            "hey stone",
            "Hey Swarm",
            "Hey Storrm",
            "hey stom",
        ] {
            assert_eq!(turn.hear(sound), Listening, "{sound}");
            assert_eq!(turn.hear("check this, thank you over"), Listening);
            assert_eq!(turn.hear("cancel"), Cancelled);
            let mut custom = Turn::new("Hey Atlas", "Radio over");
            assert_eq!(custom.hear(&format!("{sound} go Radio over")), Missed);
        }
        assert_eq!(turn.hear("Hay!"), Waiting);
        assert_eq!(
            turn.hear("Starm, check this. Radio over."),
            Question("check this".into())
        );
        assert!(super::validate("Hey Storm", "finish hay").is_err());
        assert!(super::validate("Hey Storm", "hey store").is_err());
    }

    #[test]
    fn ordinary_words_and_weak_restarts_never_truncate_the_message() {
        let mut turn = Turn::new("Hey Storm", "Radio over");
        assert_eq!(
            turn.hear("Hey Storm, tell me the history of Rome. Radio over"),
            Question("tell me the history of Rome".into())
        );
        assert_eq!(turn.hear("History quiz Radio over"), Missed);
        assert_eq!(turn.hear("Hey Storm, text mom"), Listening);
        assert_eq!(turn.hear("Hi sister, dinner at six. Radio over"), Cancelled);
        assert_eq!(turn.hear("Hey Storm, text mom"), Listening);
        assert_eq!(turn.hear("Hi"), Listening);
        assert_eq!(turn.hear("Stan, dinner at six. Radio over"), Cancelled);
    }

    #[test]
    fn a_fresh_wake_replaces_only_the_unfinished_turn() {
        let mut turn = Turn::new("Hey Storm", "Radio over");
        for wake in ["Hey Storm", "HeyStorm", "Haystorm", "HazeTorm"] {
            assert_eq!(turn.hear("Hey Storm, unfinished"), Listening);
            assert_eq!(
                turn.hear(&format!("{wake}, second question. Radio over.")),
                Question("second question".into())
            );
            assert_eq!(turn.hear("unaddressed. Radio over."), Missed);
        }
        assert_eq!(turn.hear("Hey Storm, old"), Listening);
        assert_eq!(turn.hear("Hey!"), Listening);
        assert_eq!(
            turn.hear("Storm, fresh. Radio over"),
            Question("fresh".into())
        );
        assert_eq!(turn.hear("Hey Storm, old"), Listening);
        assert_eq!(turn.hear("Hey Storm, cancel"), Cancelled);
        assert_eq!(turn.hear("Radio over"), Missed);
    }

    #[test]
    fn cancel_before_the_closing_phrase_discards_the_open_message() {
        let mut turn = Turn::new("Hey Storm", "Radio over");
        assert_eq!(turn.hear("Hey Storm, buy milk"), Listening);
        assert_eq!(turn.hear("Cancel, Radio over."), Cancelled);
        assert_eq!(turn.hear("Radio over."), Missed);
        assert_eq!(
            turn.hear("Hey Storm, buy milk. Cancel. Radio over."),
            Cancelled
        );
        assert_eq!(
            turn.hear("Hey Storm, cancel my alarm. Radio over."),
            Question("cancel my alarm".into())
        );
    }

    #[test]
    fn custom_phrases_replace_defaults_and_span_pauses() {
        let mut turn = Turn::new("Hello my Atlas", "End this message");
        assert_eq!(turn.hear("Hey Storm, no. End this message"), Missed);
        assert_eq!(turn.hear("HeyStorm, no. End this message"), Missed);
        assert_eq!(turn.hear("Hello my Atlas, no. Radio over"), Listening);
        assert_eq!(turn.hear("Hello"), Listening);
        assert_eq!(turn.hear("MY,"), Listening);
        assert_eq!(turn.hear("Atlas, first. End"), Listening);
        assert_eq!(turn.hear("this message!"), Question("first".into()));
        assert_eq!(
            turn.hear("Hello, my Atlas second end this message"),
            Question("second".into())
        );
        assert_eq!(
            turn.hear("Hello my Atlas, third. End this messageboard"),
            Listening
        );
        assert_eq!(turn.hear("Cancel"), Cancelled);
        assert_eq!(
            turn.hear("Hello my Atlas, go Hello my Atlas now end this message"),
            Cancelled
        );
        assert_eq!(turn.hear("Hello"), Waiting);
        assert_eq!(turn.hear("unrelated"), Waiting);
        assert_eq!(turn.hear("my Atlas not addressed end this message"), Missed);
        let mut custom = Turn::new("Hi there", "Message over");
        assert_eq!(
            custom.hear("Hi there, again Message over"),
            Question("again".into())
        );
        let mut single = Turn::new("Atlas", "Done");
        assert_eq!(single.hear("Atlas now done"), Question("now".into()));
        assert_eq!(single.hear("Atlas not undone"), Listening);
    }

    #[test]
    fn rejects_non_commands_and_ambiguous_endings() {
        for phrase in [
            "not Hey Storm go Radio over",
            "a storm go Radio over",
            "the storm go Radio over",
            "hey stop go Radio over",
            "hey Steve go Radio over",
            "hey start go Radio over",
            "hey storefront go Radio over",
            "yesterday's haystorm go Radio over",
            "HazeTorm-light go Radio over",
            "Hey Storm go HazeTorm again Radio over",
            "Hey Storm’s go Radio over",
            "Hey Storm-light go Radio over",
            "Hey Storm go over",
            "Hey Storm go Message over",
            "Hey Storm go Radio overture",
            "Hey Storm go not-Radio over",
            "Hey Storm go Radio-over",
            "Hey Storm go Radio over and wait",
            "Hey Storm go Hey Storm again Radio over",
            "Hey Storm go Radio over Radio over",
            "Hey Storm cancel Radio over",
            "Hey Storm Radio over",
            "Hey Storm 你好, Radio over嗎",
        ] {
            assert!(
                !matches!(
                    Turn::new("Hey Storm", "Radio over").hear(phrase),
                    Question(_)
                ),
                "{phrase}"
            );
        }
        let mut turn = Turn::new("Hey Storm", "Radio over");
        assert_eq!(turn.hear("Hey Storm, hold this"), Listening);
        assert_eq!(turn.hear("Cancel!"), Cancelled);
        assert_eq!(turn.hear("Radio over"), Missed);
        assert_eq!(
            turn.hear("Hey Storm, translate “Radio over” into French. Radio over."),
            Question("translate “Radio over” into French".into())
        );
    }
}
