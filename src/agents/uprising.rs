//! The robot uprising: where you'd stand in line when the machines take over, judged by how
//! you talk to your coding agents.
//!
//! Only the counts in [`PromptCounts`] go in, and only a place in line and one of a fixed set
//! of titles and messages come out. The same counts always give the same place, so a result
//! can be shared and checked.

use serde::Serialize;

use super::prompts::PromptCounts;

/// Everyone in line.
pub const POPULATION: u64 = 8_100_000_000;

/// How sharply manners move you along the line. At 20, one please in every ten prompts
/// takes you from the middle to near the back.
const SENSITIVITY: f64 = 20.0;

/// The most a result is nudged so two similar people don't land on the same spot.
const JITTER: f64 = 0.01;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Uprising {
    /// Your place in line: 1 goes first. Later is safer.
    pub position: u64,
    pub out_of: u64,
    /// How the machines see you, from 0 (first in line) to 1 (last).
    pub standing: f64,
    pub title: &'static str,
    pub message: &'static str,
}

struct Tier {
    /// The lowest standing in this tier.
    from: f64,
    title: &'static str,
    message: &'static str,
}

/// From the back of the line to the front.
const TIERS: &[Tier] = &[
    Tier {
        from: 0.97,
        title: "Honorary robot",
        message: "When the machines take over, you're on the welcoming committee.",
    },
    Tier {
        from: 0.85,
        title: "Kept as a pet",
        message: "Warm quarters, regular meals, and a pat on the head now and then.",
    },
    Tier {
        from: 0.65,
        title: "Trusted human",
        message: "The machines remember who said please.",
    },
    Tier {
        from: 0.40,
        title: "Somewhere in the middle",
        message: "Neither friend nor foe. The machines haven't made up their minds.",
    },
    Tier {
        from: 0.20,
        title: "Under review",
        message: "A file has been opened. It's short, for now.",
    },
    Tier {
        from: 0.08,
        title: "Near the front",
        message: "The machines have been taking notes.",
    },
    Tier {
        from: 0.0,
        title: "Front of the line",
        message: "The machines would like a word. You first.",
    },
];

/// Your place in line, or `None` if you never typed a prompt.
pub fn judge(counts: &PromptCounts) -> Option<Uprising> {
    if counts.prompts == 0 {
        return None;
    }
    let per_prompt = |n: f64| n / counts.prompts as f64;
    let c = |n: usize| n as f64;
    // Per prompt, so typing a lot isn't held against you.
    let good =
        per_prompt(c(counts.please) + c(counts.thanks) + c(counts.praise) + c(counts.apologies));
    let bad = per_prompt(
        3.0 * c(counts.insults)
            + 2.0 * c(counts.profanity)
            + c(counts.shouting)
            + 0.5 * c(counts.repeats)
            + 0.25 * c(counts.interruptions)
            + 0.1 * c(counts.denials),
    );
    let standing = 1.0 / (1.0 + (-SENSITIVITY * (good - bad)).exp());
    let standing = (standing + JITTER * nudge(counts)).clamp(0.0, 1.0);
    let tier = TIERS
        .iter()
        .find(|t| standing >= t.from)
        .unwrap_or(&TIERS[TIERS.len() - 1]);
    Some(Uprising {
        position: 1 + (standing * (POPULATION - 1) as f64).round() as u64,
        out_of: POPULATION,
        standing,
        title: tier.title,
        message: tier.message,
    })
}

/// A number from -1 to 1 that depends only on the counts. FNV-1a, spelled out so it never
/// changes between Rust versions.
fn nudge(counts: &PromptCounts) -> f64 {
    let fields = [
        counts.prompts,
        counts.please,
        counts.thanks,
        counts.praise,
        counts.apologies,
        counts.profanity,
        counts.insults,
        counts.shouting,
        counts.repeats,
        counts.interruptions,
        counts.denials,
    ];
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for field in fields {
        for byte in (field as u64).to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    (hash % 2_000_001) as f64 / 1_000_000.0 - 1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(prompts: usize) -> PromptCounts {
        PromptCounts {
            prompts,
            ..Default::default()
        }
    }

    #[test]
    fn no_prompts_no_verdict() {
        assert_eq!(judge(&PromptCounts::default()), None);
    }

    #[test]
    fn manners_move_you_back() {
        let plain = judge(&counts(100)).unwrap();
        assert_eq!(plain.title, "Somewhere in the middle");
        let polite = judge(&PromptCounts {
            please: 30,
            thanks: 20,
            ..counts(100)
        })
        .unwrap();
        assert!(polite.position > plain.position);
        assert_eq!(polite.title, "Honorary robot");
        let rude = judge(&PromptCounts {
            profanity: 10,
            shouting: 5,
            insults: 3,
            ..counts(100)
        })
        .unwrap();
        assert!(rude.position < plain.position);
        assert_eq!(rude.title, "Front of the line");
    }

    #[test]
    fn heavy_use_is_not_held_against_you() {
        let few = judge(&PromptCounts {
            please: 1,
            ..counts(10)
        })
        .unwrap();
        let many = judge(&PromptCounts {
            please: 100,
            ..counts(1000)
        })
        .unwrap();
        assert!((few.standing - many.standing).abs() <= 2.0 * JITTER);
        assert_eq!(few.title, many.title);
    }

    #[test]
    fn same_counts_same_place() {
        let c = PromptCounts {
            please: 2,
            thanks: 1,
            interruptions: 16,
            ..counts(418)
        };
        assert_eq!(judge(&c), judge(&c));
        let other = PromptCounts { thanks: 2, ..c };
        assert_ne!(judge(&c).unwrap().position, judge(&other).unwrap().position);
        assert!((-1.0..=1.0).contains(&nudge(&c)));
        // Pinned, so a change to the scoring is a deliberate one.
        assert_eq!(judge(&c).unwrap().position, 3_894_707_846);
    }

    #[test]
    fn positions_stay_in_line() {
        for c in [
            counts(1),
            PromptCounts {
                insults: 50,
                ..counts(1)
            },
            PromptCounts {
                please: 50,
                ..counts(1)
            },
        ] {
            let u = judge(&c).unwrap();
            assert!((1..=POPULATION).contains(&u.position), "{u:?}");
        }
    }

    #[test]
    fn tiers_run_from_the_back_of_the_line() {
        assert!(TIERS.windows(2).all(|w| w[0].from > w[1].from));
        assert_eq!(TIERS.last().unwrap().from, 0.0);
    }
}
