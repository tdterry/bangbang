//! Your shell personality: the category of program you ran most.
//!
//! Categories live in `assets/categories.toml`, embedded at build time.

use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use super::{Ranked, rank};

#[derive(Debug, Clone, Serialize)]
pub struct Personality {
    pub title: String,
    pub blurb: String,
    /// The winning category's label, e.g. `version control`.
    pub category: String,
    /// Its share of categorized program runs.
    pub percent: f64,
    /// The top categories, by share of categorized program runs.
    pub breakdown: Vec<Ranked>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Category {
    label: String,
    title: String,
    blurb: String,
    programs: Vec<String>,
    /// Programs starting with any of these also count, e.g. `kube` for `kubectx`.
    #[serde(default)]
    prefixes: Vec<String>,
}

static CATEGORIES: LazyLock<BTreeMap<String, Category>> = LazyLock::new(|| {
    toml::from_str(include_str!("../../assets/categories.toml"))
        .expect("assets/categories.toml is valid (checked by a test)")
});

/// With no category above this share, you're a bit of everything.
const YAK_SHAVER_PERCENT: f64 = 25.0;

/// The label of the category `program` belongs to, if any. Case-insensitive.
pub fn category_of(program: &str) -> Option<&'static str> {
    let program = program.to_lowercase();
    let categories = &*CATEGORIES;
    categories
        .values()
        .find(|c| c.programs.contains(&program))
        .or_else(|| {
            categories
                .values()
                .find(|c| c.prefixes.iter().any(|p| program.starts_with(p.as_str())))
        })
        .map(|c| c.label.as_str())
}

pub(super) fn build(programs: &HashMap<String, usize>) -> Option<Personality> {
    let mut by_category: HashMap<&'static str, usize> = HashMap::new();
    for (program, &count) in programs {
        if let Some(label) = category_of(program) {
            *by_category.entry(label).or_default() += count;
        }
    }
    let categorized: usize = by_category.values().sum();
    if categorized == 0 {
        return None;
    }
    let breakdown = rank(
        by_category
            .into_iter()
            .map(|(label, n)| (label.to_string(), n, categorized))
            .collect(),
        5,
    );
    let top = &breakdown[0];
    let (title, blurb) = if top.percent < YAK_SHAVER_PERCENT {
        (
            "The Yak Shaver".to_string(),
            "A little of everything: no kind of command took more than a quarter of your time."
                .to_string(),
        )
    } else {
        let category = CATEGORIES
            .values()
            .find(|c| c.label == top.name)
            .expect("breakdown labels come from CATEGORIES");
        (category.title.clone(), category.blurb.clone())
    };
    Some(Personality {
        title,
        blurb,
        category: top.name.clone(),
        percent: top.percent,
        breakdown,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_file_is_valid_and_unambiguous() {
        let mut owner: HashMap<&str, &str> = HashMap::new();
        for (key, category) in CATEGORIES.iter() {
            for program in &category.programs {
                assert_eq!(program, &program.to_lowercase(), "{program} in {key}");
                if let Some(other) = owner.insert(program, key) {
                    panic!("{program} is in both {other} and {key}");
                }
            }
        }
        assert!(CATEGORIES.len() >= 8);
    }

    #[test]
    fn looks_up_programs_and_prefixes() {
        assert_eq!(category_of("git"), Some("version control"));
        assert_eq!(category_of("Get-ChildItem"), Some("navigation"));
        assert_eq!(category_of("kubecontrol"), Some("containers"));
        assert_eq!(category_of("definitely-not-a-tool"), None);
    }

    fn programs(counts: &[(&str, usize)]) -> HashMap<String, usize> {
        counts.iter().map(|&(p, n)| (p.to_string(), n)).collect()
    }

    #[test]
    fn the_biggest_category_wins() {
        let p = build(&programs(&[
            ("git", 60),
            ("gh", 10),
            ("ls", 30),
            ("mystery", 500),
        ]))
        .unwrap();
        assert_eq!(p.title, "The Git Historian");
        assert_eq!(p.category, "version control");
        assert_eq!(p.percent, 70.0);
        assert_eq!(p.breakdown[1].name, "navigation");
    }

    #[test]
    fn an_even_spread_is_a_yak_shaver() {
        let p = build(&programs(&[
            ("git", 20),
            ("ls", 20),
            ("docker", 20),
            ("vim", 20),
            ("curl", 20),
        ]))
        .unwrap();
        assert_eq!(p.title, "The Yak Shaver");
    }

    #[test]
    fn nothing_categorized_means_no_personality() {
        assert!(build(&programs(&[("mystery", 5)])).is_none());
    }
}
