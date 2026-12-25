//! Making a narrative that the National Cyber Crime Reporting Portal (cybercrime.gov.in)
//! accepts in its incident description: 200 to 1500 characters, no special characters.
//!
//! The portal publishes no exact list of refused characters, and guides disagree, so
//! this keeps only what is safe under all of them: letters and digits of any script,
//! spaces, full stops and commas. Everything else becomes one of those or is dropped.
//! The person's own text is never changed in the database, only in this copy.

use std::ops::RangeInclusive;

/// The portal's limits for the incident description, in characters.
pub const MIN_CHARS: usize = 200;
pub const MAX_CHARS: usize = 1500;

/// A narrative ready to paste into the portal, and what was done to get there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafeNarrative {
    pub text: String,
    /// How many characters come from the person's own narrative.
    pub own_characters: usize,
    /// Saved case facts were added after it to reach [`MIN_CHARS`].
    pub facts_added: bool,
    /// The end was cut to fit [`MAX_CHARS`].
    pub shortened: bool,
}

/// Clean `narrative` and fit it into the portal's limits.
///
/// If it is too short, sentences from `facts` (things already saved in the case, never
/// made up) are added after it, one by one, until it is long enough. If they run out
/// first the text stays short, and the caller has to say so.
pub fn safe_narrative(narrative: &str, facts: &[String]) -> SafeNarrative {
    let own = sanitize(narrative);
    let mut text = shorten(&own);
    let shortened = text != own;
    let own_characters = count(&text);
    let mut facts_added = false;
    for fact in facts {
        if count(&text) >= MIN_CHARS {
            break;
        }
        let fact = sanitize(fact);
        if fact.is_empty() {
            continue;
        }
        if !text.is_empty() {
            text.push_str(if text.ends_with('.') { " " } else { ". " });
        }
        text.push_str(&fact);
        if !text.ends_with('.') {
            text.push('.');
        }
        facts_added = true;
    }
    SafeNarrative {
        text: shorten(&text),
        own_characters,
        facts_added,
        shortened,
    }
}

pub fn count(s: &str) -> usize {
    s.chars().count()
}

/// What separates two pieces of kept text. Of several in a row the strongest wins.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Gap {
    None,
    Space,
    Comma,
    Stop,
}

/// Only letters, digits, spaces, full stops and commas, on one line, without doubled
/// punctuation or spaces.
pub fn sanitize(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut gap = Gap::None;
    let mut chars = input.chars().peekable();
    let mut before: Option<char> = None; // the character just before this one
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        let between = |test: fn(char) -> bool| before.is_some_and(test) && next.is_some_and(test);
        let digits: fn(char) -> bool = |c| c.is_ascii_digit();
        let word: Option<&str> = match c {
            '&' => Some("and"),
            '%' => Some("percent"),
            '₹' => Some("Rs"),
            '@' if between(is_kept) => Some("at"),
            _ => None,
        };
        if is_kept(c) {
            push(&mut out, &mut gap, c);
        } else if let Some(word) = word {
            gap = gap.max(Gap::Space);
            word.chars().for_each(|w| push(&mut out, &mut gap, w));
            gap = Gap::Space;
        } else if is_dropped(c) {
            // Nothing takes its place: "don't" becomes "dont".
            continue;
        } else if (c == '.' && between(is_kept)) || (c == ',' && between(digits)) {
            out.push(c); // 1.5 or example.com or 10,000
        } else if c == ':' && between(digits) {
            out.push('.'); // 10:30
        } else {
            gap = gap.max(match c {
                '.' | '!' | '?' | '…' | '\n' | '।' | '॥' | '۔' | '؟' | '。' => Gap::Stop,
                ',' | ';' | '،' | '؛' | '、' => Gap::Comma,
                _ => Gap::Space,
            });
        }
        before = Some(c);
    }
    if gap == Gap::Stop && !out.is_empty() {
        out.push('.');
    }
    out
}

fn push(out: &mut String, gap: &mut Gap, c: char) {
    if !out.is_empty() {
        out.push_str(match gap {
            Gap::None => "",
            Gap::Space => " ",
            Gap::Comma => ", ",
            Gap::Stop => ". ",
        });
    }
    *gap = Gap::None;
    out.push(c);
}

/// The Indic blocks, Devanagari to Sinhala. Their vowel signs and viramas are not
/// "letters" to Unicode, but without them the words are wrong.
const INDIC: RangeInclusive<char> = '\u{0900}'..='\u{0DFF}';

fn is_kept(c: char) -> bool {
    match c {
        _ if c.is_ascii() => c.is_ascii_alphanumeric(),
        // Dandas, the abbreviation sign, and Bengali, Gujarati and Tamil currency and other signs.
        '\u{0964}' | '\u{0965}' | '\u{0970}' => false,
        '\u{09F2}'..='\u{09FB}' | '\u{0AF0}' | '\u{0AF1}' | '\u{0BF0}'..='\u{0BFA}' => false,
        _ if INDIC.contains(&c) => true,
        // Accents, Arabic vowel marks and Arabic and Urdu digits.
        '\u{0300}'..='\u{036F}' | '\u{064B}'..='\u{0669}' | '\u{06F0}'..='\u{06F9}' => true,
        _ => c.is_alphabetic(),
    }
}

/// Removed without leaving a gap: apostrophes, and invisible joiners, direction marks
/// and emoji variation selectors.
fn is_dropped(c: char) -> bool {
    matches!(
        c,
        '\'' | '‘' | '’' | '\u{00AD}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2069}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}'
    )
}

/// Cut sanitized text to [`MAX_CHARS`]: after the last full sentence if that keeps most
/// of it, else after the last whole word.
fn shorten(s: &str) -> String {
    let Some((limit, _)) = s.char_indices().nth(MAX_CHARS) else {
        return s.to_string();
    };
    let head = &s[..limit];
    if s[limit..].starts_with(' ') && head.ends_with('.') {
        return head.to_string();
    }
    if let Some(i) = head.rfind(". ")
        && count(&head[..=i]) >= MAX_CHARS * 3 / 4
    {
        return head[..=i].to_string();
    }
    let cut = if s[limit..].starts_with(' ') {
        head
    } else {
        head.rfind(' ').map_or(head, |i| &head[..i])
    };
    cut.trim_end_matches([',', ' ']).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn special_characters_become_plain_text() {
        for (input, expected) in [
            (
                "He said: \"pay $500 & more!!\"",
                "He said pay 500 and more.",
            ),
            ("don't / can’t (really)", "dont cant really"),
            ("a -- b ,, c ; d", "a b, c, d"),
            ("One.\n\nTwo\r\nThree", "One. Two. Three"),
            (
                "at 10:30, sent 1,500.50 (50%)",
                "at 10.30, sent 1,500.50 50 percent",
            ),
            (
                "me@example.com @someone #tag",
                "me at example.com someone tag",
            ),
            ("https://x.com/a_b?c=1", "https x.com a b. c 1"),
            ("ok 😟👍🏽 fine\u{200b}", "ok fine"),
            ("<script>alert('x')</script>", "script alert x script"),
            ("₹5000 paid", "Rs 5000 paid"),
            ("...!?", ""),
            ("  , hello ,", "hello"),
            ("wait... what?!", "wait. what."),
        ] {
            assert_eq!(sanitize(input), expected, "{input}");
        }
    }

    #[test]
    fn indian_scripts_keep_their_vowel_signs() {
        assert_eq!(
            sanitize("वह मुझे धमकी दे रहा है। क्या करूँ?"),
            "वह मुझे धमकी दे रहा है. क्या करूँ."
        );
        assert_eq!(sanitize("என்னை மிரட்டுகிறார்!"), "என்னை மிரட்டுகிறார்.");
        assert_eq!(sanitize("وہ مجھے دھمکا رہا ہے۔"), "وہ مجھے دھمکا رہا ہے.");
        assert_eq!(sanitize("José"), "José");
    }

    #[test]
    fn whatever_goes_in_only_allowed_characters_come_out() {
        let all: String = (0u32..0x3000)
            .chain(0x1F300..0x1F700)
            .filter_map(char::from_u32)
            .flat_map(|c| [c, 'a'])
            .collect();
        let out = sanitize(&all);
        assert!(
            out.chars()
                .all(|c| is_kept(c) || matches!(c, ' ' | '.' | ','))
        );
        assert!(!out.contains("  ") && !out.contains(".."), "no doubles");
        assert_eq!(sanitize(&out), out, "cleaning twice changes nothing");
    }

    #[test]
    fn short_narratives_get_case_facts_only_until_long_enough() {
        let facts: Vec<String> = (0..5)
            .map(|i| format!("Fact {i} {}", "x".repeat(90)))
            .collect();
        let n = safe_narrative("He threatened me!", &facts);
        assert!(n.text.starts_with("He threatened me. Fact 0 "));
        assert!(n.facts_added && !n.shortened);
        assert_eq!(n.own_characters, 17);
        assert!(count(&n.text) >= MIN_CHARS);
        assert!(
            !n.text.contains("Fact 2"),
            "no more than needed: {}",
            n.text
        );

        let n = safe_narrative("Too short", &[]);
        assert_eq!(n.text, "Too short", "nothing is made up");
        assert!(!n.facts_added);
        assert_eq!(safe_narrative("😟", &[]).own_characters, 0);
    }

    #[test]
    fn long_enough_narratives_get_nothing_added() {
        let text = "word ".repeat(40) + "end";
        let n = safe_narrative(&text, &["Fact".into()]);
        assert_eq!(n.text, text);
        assert!(!n.facts_added && !n.shortened);
    }

    #[test]
    fn long_narratives_are_cut_at_a_sentence_or_word() {
        // 1500 characters in, but "&" grows into "and".
        let n = safe_narrative(&"ab & ".repeat(300), &[]);
        assert!(n.shortened);
        assert!(count(&n.text) <= MAX_CHARS);
        assert!(n.text.ends_with(" ab") || n.text.ends_with(" and"));

        let n = safe_narrative(&"अब यह हुआ। ".repeat(200), &[]);
        assert!(n.shortened && n.text.ends_with("हुआ."));
        assert!((MAX_CHARS - 20..=MAX_CHARS).contains(&count(&n.text)));

        let n = safe_narrative(&"a".repeat(1600), &[]);
        assert_eq!(count(&n.text), MAX_CHARS);
        let exact = "a".repeat(MAX_CHARS);
        assert!(!safe_narrative(&exact, &[]).shortened);
    }
}
