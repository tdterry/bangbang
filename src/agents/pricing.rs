//! What tokens cost: public API list prices from `assets/pricing.toml`, embedded in the
//! binary. Nothing is fetched; `~/.config/bangbang/pricing.toml` can override entries.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

use super::Usage;

const EMBEDDED: &str = include_str!("../../assets/pricing.toml");

#[derive(Debug, Clone, Deserialize)]
pub struct Pricing {
    /// When the prices were copied, e.g. `2026-12-10`.
    pub as_of: String,
    pub source: String,
    /// Dollars per 1,000 server-side web searches.
    pub web_search_per_1000: f64,
    /// Multiplier on every price for US-only inference.
    pub us_inference: f64,
    #[serde(rename = "model")]
    pub models: Vec<ModelPrice>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModelPrice {
    pub id: String,
    /// Other IDs for the same model, e.g. `claude-opus-4-0`.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// The model's name, e.g. `Claude Opus 5.5`.
    pub name: String,
    #[serde(flatten)]
    pub rates: Rates,
    /// Fast mode's input and output prices; cache prices scale with input.
    pub fast: Option<Fast>,
    /// Higher prices for long prompts.
    pub long_context: Option<LongContext>,
}

/// Dollars per million tokens.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Rates {
    pub input: f64,
    pub output: f64,
    pub cache_write_5m: f64,
    pub cache_write_1h: f64,
    pub cache_read: f64,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Fast {
    pub input: f64,
    pub output: f64,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct LongContext {
    /// Applies when a request's prompt (input plus cache reads and writes) is over this.
    pub over: u64,
    #[serde(flatten)]
    pub rates: Rates,
}

/// A user's `pricing.toml`: model entries that replace or add to the embedded ones.
#[derive(Deserialize)]
struct Overrides {
    as_of: Option<String>,
    #[serde(default, rename = "model")]
    models: Vec<ModelPrice>,
}

/// One response's price.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Priced {
    pub usd: f64,
    /// It ran in fast mode, which has no price listed for this model, so it's priced at
    /// the standard rate.
    pub standard_speed: bool,
}

impl Pricing {
    pub fn embedded() -> Self {
        toml::from_str(EMBEDDED).expect("assets/pricing.toml is valid")
    }

    /// The embedded prices, with entries from `path` replacing or adding to them when the
    /// file exists.
    pub fn with_overrides(path: &Path) -> Result<Self> {
        let mut pricing = Self::embedded();
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(pricing),
            Err(err) => return Err(err).with_context(|| format!("can't read {}", path.display())),
        };
        let overrides: Overrides = toml::from_str(&text).with_context(|| {
            format!("can't understand {}; fix it, or delete it", path.display())
        })?;
        if let Some(as_of) = overrides.as_of {
            pricing.as_of = as_of;
        }
        for model in overrides.models {
            match pricing.models.iter_mut().find(|m| m.id == model.id) {
                Some(existing) => *existing = model,
                None => pricing.models.push(model),
            }
        }
        Ok(pricing)
    }

    /// The price entry for a model ID as an agent logged it. Dated IDs
    /// (`claude-sonnet-4-5-20250929`), Bedrock IDs (`us.anthropic.claude-…-v1:0`), and
    /// Vertex IDs (`claude-opus-4-5@20251101`) find their model too.
    pub fn find(&self, model: &str) -> Option<&ModelPrice> {
        let id = normalize(model);
        self.models.iter().find(|m| {
            std::iter::once(&m.id)
                .chain(&m.aliases)
                .any(|candidate| matches(&id, candidate))
        })
    }

    /// What one API response cost at list prices.
    pub fn cost(&self, price: &ModelPrice, usage: &Usage) -> Priced {
        let prompt = usage.input + usage.cache_write_5m + usage.cache_write_1h + usage.cache_read;
        let mut rates = match price.long_context {
            Some(long) if prompt > long.over => long.rates,
            _ => price.rates,
        };
        let mut standard_speed = false;
        if usage.fast {
            match price.fast {
                Some(fast) => {
                    let scale = fast.input / price.rates.input;
                    rates = Rates {
                        input: fast.input,
                        output: fast.output,
                        cache_write_5m: price.rates.cache_write_5m * scale,
                        cache_write_1h: price.rates.cache_write_1h * scale,
                        cache_read: price.rates.cache_read * scale,
                    };
                }
                None => standard_speed = true,
            }
        }
        let per_million = usage.input as f64 * rates.input
            + usage.output as f64 * rates.output
            + usage.cache_write_5m as f64 * rates.cache_write_5m
            + usage.cache_write_1h as f64 * rates.cache_write_1h
            + usage.cache_read as f64 * rates.cache_read;
        let mut usd = per_million / 1_000_000.0;
        if usage.us_only {
            usd *= self.us_inference;
        }
        usd += usage.web_searches as f64 * self.web_search_per_1000 / 1000.0;
        Priced {
            usd,
            standard_speed,
        }
    }
}

/// A logged model ID reduced to the API's: no cloud prefix or suffix, no `[1m]`.
fn normalize(model: &str) -> String {
    let mut id = model.trim().to_ascii_lowercase();
    if let Some(i) = id.find("anthropic.") {
        id.drain(..i + "anthropic.".len());
    }
    if let Some(i) = id.find(['@', '[']) {
        id.truncate(i);
    }
    // Bedrock's `-v1:0`.
    if let Some(i) = id.rfind("-v")
        && id[i + 2..].chars().all(|c| c.is_ascii_digit() || c == ':')
        && id.len() > i + 2
    {
        id.truncate(i);
    }
    id
}

/// `id` is `candidate`, or `candidate` with a date: `-YYYYMMDD`.
fn matches(id: &str, candidate: &str) -> bool {
    id == candidate
        || id
            .strip_prefix(candidate)
            .and_then(|rest| rest.strip_prefix('-'))
            .is_some_and(|date| date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(model: &str) -> Usage {
        Usage {
            model: model.into(),
            ..Default::default()
        }
    }

    #[test]
    fn embedded_prices_parse_and_are_sane() {
        let pricing = Pricing::embedded();
        assert!(pricing.models.len() > 15);
        for m in &pricing.models {
            let r = m.rates;
            assert!(r.output > r.input, "{}", m.id);
            assert!(r.cache_read < r.input, "{}", m.id);
            assert_eq!(r.cache_write_5m, r.input * 1.25, "{}", m.id);
            assert_eq!(r.cache_write_1h, r.input * 2.0, "{}", m.id);
        }
        let ids: Vec<_> = pricing.models.iter().map(|m| &m.id).collect();
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(ids.len(), unique.len(), "duplicate model IDs");
    }

    #[test]
    fn finds_models_by_any_spelling() {
        let pricing = Pricing::embedded();
        let name = |id: &str| pricing.find(id).map(|m| m.name.as_str());
        assert_eq!(name("claude-opus-5-5"), Some("Claude Opus 5.5"));
        assert_eq!(
            name("claude-sonnet-4-5-20250929"),
            Some("Claude Sonnet 4.5")
        );
        assert_eq!(name("claude-sonnet-4-20250514"), Some("Claude Sonnet 4"));
        assert_eq!(name("claude-opus-4-0"), Some("Claude Opus 4"));
        assert_eq!(name("claude-opus-4-1-20250805"), Some("Claude Opus 4.1"));
        assert_eq!(
            name("us.anthropic.claude-opus-4-1-20250805-v1:0"),
            Some("Claude Opus 4.1")
        );
        assert_eq!(name("claude-opus-4-5@20251101"), Some("Claude Opus 4.5"));
        assert_eq!(name("claude-opus-4-6[1m]"), Some("Claude Opus 4.6"));
        // A version number is not a date.
        assert_eq!(name("claude-sonnet-4-7"), None);
        assert_eq!(name("<synthetic>"), None);
        assert_eq!(name("gpt-5"), None);
    }

    #[test]
    fn prices_every_kind_of_token() {
        let pricing = Pricing::embedded();
        let opus = pricing.find("claude-opus-5-5").unwrap();
        let u = Usage {
            input: 1_000_000,
            output: 1_000_000,
            cache_write_5m: 1_000_000,
            cache_write_1h: 1_000_000,
            cache_read: 1_000_000,
            ..usage("claude-opus-5-5")
        };
        // 4 + 20 + 5 + 8 + 0.20
        assert!((pricing.cost(opus, &u).usd - 37.20).abs() < 1e-9);

        // Fast mode doubles Opus 5.5, cache prices included.
        let fast = pricing.cost(
            opus,
            &Usage {
                fast: true,
                ..u.clone()
            },
        );
        assert!((fast.usd - 74.40).abs() < 1e-9, "{fast:?}");
        assert!(!fast.standard_speed);

        // No fast price listed: standard rate, flagged.
        let sonnet = pricing.find("claude-sonnet-5-5").unwrap();
        let slow = pricing.cost(
            sonnet,
            &Usage {
                fast: true,
                ..u.clone()
            },
        );
        assert!(slow.standard_speed);

        // US-only inference and web searches.
        let one = Usage {
            input: 1_000_000,
            us_only: true,
            web_searches: 3,
            ..usage("claude-opus-5-5")
        };
        assert!((pricing.cost(opus, &one).usd - (4.0 * 1.1 + 0.03)).abs() < 1e-9);
    }

    #[test]
    fn long_prompts_cost_more_on_haiku_5_5() {
        let pricing = Pricing::embedded();
        let haiku = pricing.find("claude-haiku-5-5").unwrap();
        let short = Usage {
            input: 1_000,
            cache_read: 99_000,
            output: 1_000_000,
            ..usage("claude-haiku-5-5")
        };
        let long = Usage {
            cache_read: 99_001,
            ..short.clone()
        };
        assert!((pricing.cost(haiku, &short).usd - (0.0001 + 0.00099 + 0.50)).abs() < 1e-9);
        assert!((pricing.cost(haiku, &long).usd - (0.0005 + 0.00495005 + 2.50)).abs() < 1e-9);
    }

    #[test]
    fn overrides_replace_and_add_models() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pricing.toml");
        assert_eq!(
            Pricing::with_overrides(&path).unwrap().models.len(),
            Pricing::embedded().models.len()
        );
        fs::write(
            &path,
            r#"
as_of = "2027-01-01"
[[model]]
id = "claude-opus-5-5"
name = "Claude Opus 5.5"
input = 1.0
output = 2.0
cache_write_5m = 1.25
cache_write_1h = 2.0
cache_read = 0.1

[[model]]
id = "my-proxy-model"
name = "My model"
input = 1.0
output = 1.0
cache_write_5m = 1.0
cache_write_1h = 1.0
cache_read = 1.0
"#,
        )
        .unwrap();
        let pricing = Pricing::with_overrides(&path).unwrap();
        assert_eq!(pricing.as_of, "2027-01-01");
        assert_eq!(pricing.find("claude-opus-5-5").unwrap().rates.input, 1.0);
        assert!(pricing.find("claude-opus-5-5").unwrap().fast.is_none());
        assert_eq!(pricing.find("my-proxy-model").unwrap().name, "My model");

        fs::write(&path, "[[model]]\nid = 3").unwrap();
        let err = Pricing::with_overrides(&path).unwrap_err();
        assert!(format!("{err:#}").contains("can't understand"), "{err:#}");
    }
}
