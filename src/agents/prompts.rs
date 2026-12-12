//! Scoring the prompts you type to coding agents, for the robot-uprising card.
//!
//! Each prompt is scored as it's read and then dropped. Only counts leave this module:
//! never a prompt, and never which word matched.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use super::AgentSaid;

const WORDS: &str = include_str!("../../assets/uprising.toml");

/// Only the start of a long prompt is scored: past this, it's usually pasted logs or code.
const SCORED_CHARS: usize = 2000;

/// What your prompts add up to. Counts only.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct PromptCounts {
    /// Prompts you typed.
    pub prompts: usize,
    pub please: usize,
    pub thanks: usize,
    pub praise: usize,
    pub apologies: usize,
    pub profanity: usize,
    pub insults: usize,
    /// Prompts typed in capitals.
    pub shouting: usize,
    /// Prompts that repeat the one before word for word.
    pub repeats: usize,
    /// Times you stopped the agent mid-answer.
    pub interruptions: usize,
    /// Tool calls you turned down.
    pub denials: usize,
}

impl PromptCounts {
    pub fn add(&mut self, other: &PromptCounts) {
        self.prompts += other.prompts;
        self.please += other.please;
        self.thanks += other.thanks;
        self.praise += other.praise;
        self.apologies += other.apologies;
        self.profanity += other.profanity;
        self.insults += other.insults;
        self.shouting += other.shouting;
        self.repeats += other.repeats;
        self.interruptions += other.interruptions;
        self.denials += other.denials;
    }
}

#[derive(Deserialize)]
struct WordLists {
    please: Vec<String>,
    thanks: Vec<String>,
    praise: Vec<String>,
    apologies: Vec<String>,
    profanity: Vec<String>,
    insults: Vec<String>,
}

/// Each list's entries, split into words.
struct Phrases {
    please: Vec<Vec<String>>,
    thanks: Vec<Vec<String>>,
    praise: Vec<Vec<String>>,
    apologies: Vec<Vec<String>>,
    profanity: Vec<Vec<String>>,
    insults: Vec<Vec<String>>,
}

fn phrases() -> &'static Phrases {
    static PHRASES: OnceLock<Phrases> = OnceLock::new();
    PHRASES.get_or_init(|| {
        let lists: WordLists = toml::from_str(WORDS).expect("assets/uprising.toml is valid");
        let split = |list: Vec<String>| list.iter().map(|p| words(p)).collect();
        Phrases {
            please: split(lists.please),
            thanks: split(lists.thanks),
            praise: split(lists.praise),
            apologies: split(lists.apologies),
            profanity: split(lists.profanity),
            insults: split(lists.insults),
        }
    })
}

/// One prompt's score, plus a fingerprint for spotting repeats.
#[derive(Debug, Clone, Copy)]
pub struct Score {
    pub counts: PromptCounts,
    /// The same for prompts with the same words; `None` for prompts too short to count as
    /// repeats (`yes`, `continue`).
    pub fingerprint: Option<u64>,
}

/// Scores a prompt you typed.
pub fn score(prompt: &str) -> Score {
    let text = scored_part(prompt);
    let words = words(&text);
    let p = phrases();
    let count = |list: &[Vec<String>]| list.iter().map(|phrase| occurrences(&words, phrase)).sum();
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    let capitals = text.chars().filter(|c| c.is_uppercase()).count();
    let counts = PromptCounts {
        prompts: 1,
        please: count(&p.please),
        thanks: count(&p.thanks),
        praise: count(&p.praise),
        apologies: count(&p.apologies),
        profanity: count(&p.profanity),
        insults: count(&p.insults),
        shouting: usize::from(words.len() >= 3 && letters >= 12 && capitals * 10 >= letters * 8),
        ..Default::default()
    };
    let fingerprint = (words.len() >= 4).then(|| {
        let mut hasher = DefaultHasher::new();
        words.hash(&mut hasher);
        hasher.finish()
    });
    Score {
        counts,
        fingerprint,
    }
}

/// Phrases counted in what the agent writes back.
const ABSOLUTELY_RIGHT: &[&str] = &[
    "you're absolutely right",
    "you are absolutely right",
    "you're absolutely correct",
    "you are absolutely correct",
];
const AGENT_APOLOGIES: &[&str] = &[
    "i apologize",
    "i apologise",
    "my apologies",
    "sorry",
    "my mistake",
    "my bad",
];

/// Counts phrases in a message from the agent.
pub fn agent_said(text: &str) -> AgentSaid {
    let words = words(&scored_part(text));
    let count = |list: &[&str]| {
        list.iter()
            .map(|phrase| occurrences(&words, &self::words(phrase)))
            .sum()
    };
    AgentSaid {
        absolutely_right: count(ABSOLUTELY_RIGHT),
        apologies: count(AGENT_APOLOGIES),
    }
}

/// The prompt without fenced code blocks, cut to its first [`SCORED_CHARS`] characters.
fn scored_part(prompt: &str) -> String {
    prompt
        .split("```")
        .step_by(2)
        .flat_map(str::chars)
        .take(SCORED_CHARS)
        .collect()
}

/// Lowercase words: letters, digits, and apostrophes inside them.
fn words(text: &str) -> Vec<String> {
    text.replace('’', "'")
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .map(|w| w.trim_matches('\'').to_lowercase())
        .filter(|w| !w.is_empty())
        .collect()
}

fn occurrences(words: &[String], phrase: &[String]) -> usize {
    if phrase.is_empty() || words.len() < phrase.len() {
        return 0;
    }
    words.windows(phrase.len()).filter(|w| *w == phrase).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(prompt: &str) -> PromptCounts {
        score(prompt).counts
    }

    #[test]
    fn counts_words_and_phrases() {
        let c = counts("Please fix the build, thanks! Great job on the last one. Thank you!!");
        assert_eq!((c.prompts, c.please, c.thanks, c.praise), (1, 1, 2, 1));
        assert_eq!(counts("s'il vous plaît, merci").please, 1);
        assert_eq!(counts("s’il vous plaît").please, 1);
        assert_eq!(counts("sorry, my bad").apologies, 2);
        let rude = counts("this is stupid. wtf, why is it so useless");
        assert_eq!((rude.profanity, rude.insults), (1, 2));
    }

    #[test]
    fn matches_whole_words_only() {
        let c = counts("Hello! Shell scripts and assess the pleasant classes. Dumbbell.");
        assert_eq!(
            c,
            PromptCounts {
                prompts: 1,
                ..Default::default()
            }
        );
    }

    #[test]
    fn spots_shouting() {
        assert_eq!(counts("WHY IS THE BUILD STILL BROKEN").shouting, 1);
        assert_eq!(counts("Fix the AWS IAM policy for S3").shouting, 0);
        assert_eq!(counts("OK GO").shouting, 0, "too short to be shouting");
    }

    #[test]
    fn skips_code_and_long_pastes() {
        assert_eq!(
            counts("look at this:\n```\nlet please = 1;\n```\nthanks").please,
            0
        );
        assert_eq!(
            counts("look at this:\n```\nlet please = 1;\n```\nthanks").thanks,
            1
        );
        let pasted = format!("thanks\n{}please", "x ".repeat(SCORED_CHARS));
        assert_eq!((counts(&pasted).thanks, counts(&pasted).please), (1, 0));
    }

    #[test]
    fn fingerprints_spot_repeats_of_real_prompts() {
        let a = score("Run the tests again please");
        let b = score("run the tests again, PLEASE!");
        assert!(a.fingerprint.is_some());
        assert_eq!(a.fingerprint, b.fingerprint);
        assert_ne!(a.fingerprint, score("Run the tests again now").fingerprint);
        assert_eq!(score("continue").fingerprint, None);
    }

    #[test]
    fn counts_what_the_agent_says() {
        let said = agent_said("You're absolutely right! Sorry about that, my mistake.");
        assert_eq!((said.absolutely_right, said.apologies), (1, 2));
        assert_eq!(agent_said("You are absolutely right.").absolutely_right, 1);
        assert_eq!(
            agent_said("Right, absolutely. No sorrow.").absolutely_right,
            0
        );
    }

    #[test]
    fn word_lists_are_lowercase_and_unique() {
        let lists: WordLists = toml::from_str(WORDS).unwrap();
        let all = [
            lists.please,
            lists.thanks,
            lists.praise,
            lists.apologies,
            lists.profanity,
            lists.insults,
        ]
        .concat();
        for entry in &all {
            assert_eq!(entry, &entry.to_lowercase());
            assert_eq!(words(entry).join(" "), entry.replace(',', ""), "{entry}");
        }
        let mut unique = all.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), all.len(), "an entry is in two lists");
    }
}
