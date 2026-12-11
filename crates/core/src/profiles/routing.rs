//! Routing model (gentle-pi `lib/model-routing-authority.ts`): routing
//! entries, their normalization, the model catalog entry and the thinking
//! levels.

use serde_json::{Map, Value, json};

pub const THINKING_LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
/// Reserved routing key: the orchestrator lives in Pi's `settings.json`, never
/// in `subagents.json` or an agent file.
pub const ORCHESTRATOR: &str = "orchestrator";
/// Routed by key only; they inherit Pi's persisted default (agents-config.ts).
pub(super) const PROVIDER_REVIEW_ROLES: [&str; 2] = ["review-refuter", "review-validator"];
/// lib/openai-fast-tier.ts `FAST_MODELS`.
const FAST_MODELS: [&str; 10] = [
    "gpt-5.6-luna",
    "gpt-5.6-sol",
    "gpt-5.6-terra",
    "gpt-6-astra",
    "gpt-6-sol",
    "gpt-6-luna",
    "gpt-6.1-sol",
    "gpt-6.1-terra",
    "gpt-6.2-sol",
    "gpt-6.2-astra",
];

/// One model from RPC `get_available_models`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelChoice {
    pub provider: String,
    pub id: String,
    pub name: String,
    pub reasoning: bool,
}

impl ModelChoice {
    pub fn route_id(&self) -> String {
        format!("{}/{}", self.provider, self.id)
    }

    /// `supportsOpenAIFast`, minus the `api` check the catalog entry here lacks.
    pub fn supports_fast(&self) -> bool {
        FAST_MODELS.contains(&self.id.as_str())
            && matches!(self.provider.as_str(), "openai" | "openai-codex")
    }

    /// Whether a picker search keeps this model: every word of `query`
    /// appears, ignoring case, in its name, id or provider (so `opus 5`
    /// finds `Claude Opus 5.5` and `bridge haiku` the bridge's Haiku). An
    /// empty query keeps everything.
    pub fn matches(&self, query: &str) -> bool {
        let haystack = format!("{} {} {}", self.name, self.id, self.provider).to_lowercase();
        query
            .split_whitespace()
            .all(|word| haystack.contains(&word.to_lowercase()))
    }
}

/// The current model, then the default, then the rest by provider name.
/// Provider ordering approximates Gentle Shell's locale-aware sort for IDs;
/// models within a provider stay in catalog order. `route` gives a model's
/// `provider/id`; `current` and `default` are routes too. When the backend
/// reports no usable default, pass `None`.
pub fn sort_like_shell<T>(
    models: &mut [T],
    route: impl Fn(&T) -> (String, String),
    current: Option<&str>,
    default: Option<&str>,
) {
    // Stable: equal keys keep the catalog order.
    models.sort_by_cached_key(|model| {
        let (provider, id) = route(model);
        let full = format!("{provider}/{id}");
        let rank = if current == Some(full.as_str()) {
            0
        } else if default == Some(full.as_str()) {
            1
        } else {
            2
        };
        let primary = provider
            .to_lowercase()
            .chars()
            // Give underscore its own weight just before hyphen.
            .map(|c| {
                if c == '_' {
                    2 * u32::from('-') - 1
                } else {
                    2 * u32::from(c)
                }
            })
            .collect::<Vec<_>>();
        let case = provider.chars().map(char::is_uppercase).collect::<Vec<_>>();
        (rank, primary, case, provider)
    });
}

pub fn is_thinking_level(value: &str) -> bool {
    THINKING_LEVELS.contains(&value)
}

fn is_model_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "._~:@/+%-".contains(c)
}

/// `normalizeModelId`: trimmed, non-empty, `SAFE_MODEL_ID_PATTERN`.
pub fn normalize_model_id(value: &str) -> Option<String> {
    let model = value.trim();
    (!model.is_empty() && model.chars().all(is_model_char)).then(|| model.to_string())
}

/// `isSafeAgentName`.
fn is_safe_agent_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:@/+%-".contains(c))
}

pub fn is_review_role(name: &str) -> bool {
    PROVIDER_REVIEW_ROLES.contains(&name)
}

/// One routing entry: `{ model?, thinking?, tier? }`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RouteEntry {
    pub model: Option<String>,
    pub thinking: Option<String>,
    /// `standard` | `fast`.
    pub tier: Option<String>,
}

impl RouteEntry {
    fn model(model: &str) -> Self {
        Self {
            model: Some(model.to_string()),
            ..Self::default()
        }
    }

    /// `isClearRoutingEntry`: no model and no thinking (tier does not count).
    pub fn is_clear(&self) -> bool {
        self.model.is_none() && self.thinking.is_none()
    }

    fn is_empty(&self) -> bool {
        self.is_clear() && self.tier.is_none()
    }

    fn to_json(&self) -> Value {
        let mut map = Map::new();
        if let Some(model) = &self.model {
            map.insert("model".into(), json!(model));
        }
        if let Some(thinking) = &self.thinking {
            map.insert("thinking".into(), json!(thinking));
        }
        if let Some(tier) = &self.tier {
            map.insert("tier".into(), json!(tier));
        }
        Value::Object(map)
    }
}

/// `normalizeRoutingEntry`: a legacy string is a model; an object keeps its
/// valid fields (`effort` aliases `thinking`); an empty object is an explicit
/// inherit; anything else is dropped.
pub fn normalize_entry(value: &Value) -> Option<RouteEntry> {
    match value {
        Value::String(model) => normalize_model_id(model).map(|m| RouteEntry::model(&m)),
        Value::Object(map) => {
            let text = |key: &str| map.get(key).and_then(Value::as_str);
            let model = text("model").and_then(normalize_model_id);
            let thinking = text("thinking")
                .filter(|t| is_thinking_level(t))
                .or_else(|| text("effort").filter(|t| is_thinking_level(t)))
                .map(str::to_string);
            let tier = text("tier")
                .filter(|t| matches!(*t, "standard" | "fast"))
                .map(str::to_string);
            if model.is_none() && thinking.is_none() && tier.is_none() {
                return map.is_empty().then(RouteEntry::default);
            }
            Some(RouteEntry {
                model,
                thinking,
                tier,
            })
        }
        _ => None,
    }
}

/// An ordered routing map (`AgentModelConfig`), key order as written.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Routing(pub Vec<(String, RouteEntry)>);

impl Routing {
    pub fn get(&self, key: &str) -> Option<&RouteEntry> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, e)| e)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    pub fn set(&mut self, key: &str, entry: RouteEntry) {
        match self.0.iter_mut().find(|(k, _)| k == key) {
            Some((_, slot)) => *slot = entry,
            None => self.0.push((key.to_string(), entry)),
        }
    }

    pub fn remove(&mut self, key: &str) {
        self.0.retain(|(k, _)| k != key);
    }

    pub fn iter(&self) -> impl Iterator<Item = &(String, RouteEntry)> {
        self.0.iter()
    }

    /// `profileRoleEntries`: everything but the orchestrator.
    pub fn roles(&self) -> impl Iterator<Item = &(String, RouteEntry)> {
        self.0.iter().filter(|(k, _)| k != ORCHESTRATOR)
    }

    /// `readProfileOrchestrator`: the entry when it says anything.
    pub fn orchestrator(&self) -> Option<&RouteEntry> {
        self.get(ORCHESTRATOR).filter(|e| !e.is_empty())
    }

    pub fn to_json(&self) -> Value {
        Value::Object(
            self.0
                .iter()
                .map(|(k, e)| (k.clone(), e.to_json()))
                .collect(),
        )
    }
}

/// `normalizeModelConfig`: unsafe keys and invalid entries are dropped.
pub fn normalize_routing(value: &Value) -> Option<Routing> {
    let map = value.as_object()?;
    Some(Routing(
        map.iter()
            .filter(|(name, _)| is_safe_agent_name(name))
            .filter_map(|(name, v)| normalize_entry(v).map(|e| (name.clone(), e)))
            .collect(),
    ))
}

/// `formatOrchestratorSelection`.
pub fn format_selection(entry: Option<&RouteEntry>) -> String {
    let Some(entry) = entry else {
        return "inherit".into();
    };
    match &entry.model {
        None => match &entry.thinking {
            None => "inherit".into(),
            Some(t) => format!("inherit · {t}"),
        },
        Some(model) => {
            let mut parts = vec![model.clone()];
            parts.extend(entry.thinking.clone());
            match entry.tier.as_deref() {
                Some("fast") => parts.push("Fast".into()),
                Some("standard") => parts.push("Standard".into()),
                _ => {}
            }
            parts.join(" · ")
        }
    }
}

/// `parseOrchestratorModelRef`: `provider/model`, both halves non-empty.
pub fn parse_model_ref(model: &str) -> Option<(String, String)> {
    let model = normalize_model_id(model)?;
    let (provider, id) = model.split_once('/')?;
    (!provider.is_empty() && !id.is_empty()).then(|| (provider.to_string(), id.to_string()))
}

/// `writeModelConfig`: what `models.json` holds, normalized.
pub fn normalized_json(config: &Routing) -> Value {
    normalize_routing(&config.to_json())
        .unwrap_or_default()
        .to_json()
}

/// `clampToSupportedLevel`.
pub fn clamp_level(level: &str, supported: &[&str]) -> String {
    if supported.contains(&level) {
        return level.to_string();
    }
    let start = THINKING_LEVELS
        .iter()
        .position(|l| *l == level)
        .unwrap_or(0);
    THINKING_LEVELS[start + 1..]
        .iter()
        .chain(THINKING_LEVELS[..start].iter().rev())
        .find(|l| supported.contains(l))
        .or(supported.first())
        .map_or_else(|| "off".to_string(), |l| l.to_string())
}

#[cfg(test)]
mod tests {
    use super::{ModelChoice, sort_like_shell};

    /// Gentle Shell's `supportsOpenAIFast` list, provider included.
    #[test]
    fn fast_follows_the_shell_model_list() {
        let model = |provider: &str, id: &str| ModelChoice {
            provider: provider.into(),
            id: id.into(),
            name: id.into(),
            reasoning: true,
        };
        for id in ["gpt-6.1-terra", "gpt-6.2-astra", "gpt-6.2-sol"] {
            assert!(model("openai", id).supports_fast(), "openai/{id}");
            assert!(
                model("openai-codex", id).supports_fast(),
                "openai-codex/{id}"
            );
        }
        assert!(!model("openai", "gpt-4o").supports_fast());
        assert!(!model("openrouter", "gpt-6.2-astra").supports_fast());
    }

    #[test]
    fn models_sort_current_then_default_then_provider() {
        let mut models = vec![
            ("openai", "gpt-b"),
            ("anthropic", "sonnet"),
            ("Google", "gemini"),
            ("openai", "gpt-a"),
            ("anthropic", "opus"),
            ("claude-bridge", "haiku"),
        ];
        let route = |m: &(&str, &str)| (m.0.to_string(), m.1.to_string());
        sort_like_shell(
            &mut models,
            route,
            Some("openai/gpt-a"),
            Some("claude-bridge/haiku"),
        );
        assert_eq!(
            models,
            [
                ("openai", "gpt-a"),
                ("claude-bridge", "haiku"),
                ("anthropic", "sonnet"),
                ("anthropic", "opus"),
                ("Google", "gemini"),
                ("openai", "gpt-b"),
            ]
        );
    }

    #[test]
    fn models_without_current_or_default_sort_by_provider_only() {
        let mut models = vec![("zai", "glm"), ("anthropic", "opus"), ("zai", "air")];
        let route = |m: &(&str, &str)| (m.0.to_string(), m.1.to_string());
        sort_like_shell(&mut models, route, None, Some("gone/model"));
        assert_eq!(
            models,
            [("anthropic", "opus"), ("zai", "glm"), ("zai", "air")]
        );
    }

    #[test]
    fn stale_default_does_not_displace_any_models() {
        let mut models = [
            ("zulu", "first"),
            ("x_y", "a"),
            ("x-y", "b"),
            ("Zulu", "upper"),
            ("zulu", "second"),
        ];
        sort_like_shell(
            &mut models,
            |m| (m.0.to_string(), m.1.to_string()),
            Some("zulu/second"),
            Some("missing/id"),
        );
        assert_eq!(
            models,
            [
                ("zulu", "second"),
                ("x_y", "a"),
                ("x-y", "b"),
                ("zulu", "first"),
                ("Zulu", "upper"),
            ]
        );
    }

    #[test]
    fn models_match_shell_provider_collation_es_cr() {
        let mut models = [
            ("Zulu", "upper"),
            ("team-a", "first"),
            ("team_a", "b"),
            ("zulu", "lower"),
            ("team_a", "a"),
            ("zai", "active"),
        ];
        sort_like_shell(
            &mut models,
            |m| (m.0.to_string(), m.1.to_string()),
            Some("zai/active"),
            Some("zai/active"),
        );
        assert_eq!(
            models,
            [
                ("zai", "active"),
                ("team_a", "b"),
                ("team_a", "a"),
                ("team-a", "first"),
                ("zulu", "lower"),
                ("Zulu", "upper"),
            ]
        );
    }

    fn model(provider: &str, id: &str, name: &str) -> ModelChoice {
        ModelChoice {
            provider: provider.into(),
            id: id.into(),
            name: name.into(),
            reasoning: false,
        }
    }

    #[test]
    fn search_needs_every_word_in_name_id_or_provider() {
        let opus = model("claude-bridge", "claude-opus-5-5", "Claude Opus 5.5 1M");
        assert!(opus.matches(""));
        assert!(opus.matches("  "));
        assert!(opus.matches("OPUS"));
        assert!(opus.matches("opus 5.5"));
        // Words match across fields and in any order.
        assert!(opus.matches("bridge opus"));
        assert!(opus.matches("5-5 claude"));
        assert!(!opus.matches("opus haiku"));
        assert!(!opus.matches("deepseek"));
    }
}
