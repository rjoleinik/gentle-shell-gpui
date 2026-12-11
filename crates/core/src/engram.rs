//! Engram's HTTP protocol, pure side: the observation model and decoding API
//! answers. The app does the requests (their paths are
//! `pi_rpc::remote::relay::EngramRead`'s, the same here and on another
//! machine).
//! Also what gentle-engram's session status points at ([`status_target`]).

use serde::Deserialize;

/// Engram's `store.Observation` (internal/store/store.go), the fields shown here.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Observation {
    pub id: i64,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub content: String,
    pub project: Option<String>,
    #[serde(default)]
    pub scope: String,
    pub topic_key: Option<String>,
    #[serde(default)]
    pub revision_count: i64,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

pub fn parse_observations(value: serde_json::Value) -> Vec<Observation> {
    match value {
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect(),
        _ => Vec::new(),
    }
}

/// One of Engram's projects as `/projects` lists it: its name and how many
/// memories (observations) it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSummary {
    pub name: String,
    pub memories: u64,
}

/// `/projects`' answer (`{"projects":[{"name":…,"observation_count":…}]}`):
/// the projects with a name, most memories first, then by name. A project
/// without a count has none; an answer without the list lists none.
pub fn parse_projects(value: serde_json::Value) -> Vec<ProjectSummary> {
    let mut projects: Vec<ProjectSummary> = value["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|project| {
            let name = project["name"].as_str().filter(|name| !name.is_empty())?;
            Some(ProjectSummary {
                name: name.to_string(),
                memories: project["observation_count"].as_u64().unwrap_or(0),
            })
        })
        .collect();
    projects.sort_by(|a, b| {
        b.memories
            .cmp(&a.memories)
            .then_with(|| a.name.cmp(&b.name))
    });
    projects
}

/// Observations the Memory screen adds per step while browsing with an
/// empty search.
pub const RECENT_PAGE: usize = 60;

/// `/observations/recent` has no offset, so browsing further asks again for
/// the `shown` newest plus one: the extra row only tells whether Engram holds
/// more, and is dropped.
pub fn recent_page(mut items: Vec<Observation>, shown: usize) -> (Vec<Observation>, bool) {
    let more = items.len() > shown;
    items.truncate(shown);
    (items, more)
}

/// Structured sections commonly produced by Engram's `mem_save` format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionKind {
    What,
    Why,
    Where,
    Learned,
}

impl SectionKind {
    /// The catalog key naming this section ("What").
    pub fn label_key(self) -> &'static str {
        match self {
            Self::What => "memory.section.what",
            Self::Why => "memory.section.why",
            Self::Where => "memory.section.where",
            Self::Learned => "memory.section.learned",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentSection {
    pub kind: SectionKind,
    pub body: String,
}

/// Parses Engram's `What` / `Why` / `Where` / `Learned` sections (with or without
/// `**...**` bold markers). Returns `None` if the content has non-empty text
/// before the first recognized section or contains no recognized sections, so
/// callers can fall back to full Markdown rendering.
pub fn parse_sections(content: &str) -> Option<Vec<ContentSection>> {
    let mut sections: Vec<ContentSection> = Vec::new();
    let mut current: Option<(SectionKind, Vec<&str>)> = None;

    for line in content.lines() {
        if let Some((kind, rest)) = parse_section_header(line) {
            if let Some((prev_kind, prev_lines)) = current.take() {
                push_section(&mut sections, prev_kind, &prev_lines);
            }
            let first = rest.trim();
            let lines = if first.is_empty() {
                Vec::new()
            } else {
                vec![first]
            };
            current = Some((kind, lines));
        } else if let Some((_, ref mut lines)) = current {
            lines.push(line);
        } else if !line.trim().is_empty() {
            return None;
        }
    }

    if let Some((kind, lines)) = current {
        push_section(&mut sections, kind, &lines);
    }

    (!sections.is_empty()).then_some(sections)
}

fn push_section(out: &mut Vec<ContentSection>, kind: SectionKind, lines: &[&str]) {
    let body = lines.join("\n").trim().to_string();
    if !body.is_empty() {
        out.push(ContentSection {
            kind,
            body: separate_topic_labels(body),
        });
    }
}

/// Give bold topic labels their own paragraph in the reader, without changing
/// the stored Markdown. Only direct children of prose paragraphs qualify;
/// lists, quotations, links and code keep their original structure.
fn separate_topic_labels(body: String) -> String {
    use markdown::mdast::Node;

    if !(body.contains("**") || body.contains("__")) || !body.contains(':') {
        return body;
    }
    let Ok(Node::Root(root)) = markdown::to_mdast(&body, &markdown::ParseOptions::gfm()) else {
        return body;
    };
    let mut formatted = String::new();
    let mut copied = 0;
    for block in root.children {
        let Node::Paragraph(paragraph) = block else {
            continue;
        };
        for pair in paragraph.children.windows(2) {
            let [previous, Node::Strong(label)] = pair else {
                continue;
            };
            let (Some(pos), [Node::Text(text)]) = (&label.position, label.children.as_slice())
            else {
                continue;
            };
            let before = &body[copied..pos.start.offset];
            let after = &body[pos.end.offset..];
            let value = if text.value.ends_with(':') {
                Some(after)
            } else {
                after.strip_prefix(':')
            };
            if !matches!(previous, Node::Break(_))
                && before.ends_with(char::is_whitespace)
                && value.is_some_and(|s| s.is_empty() || s.starts_with(char::is_whitespace))
            {
                formatted.push_str(before.trim_end());
                formatted.push_str("\n\n");
                copied = pos.start.offset;
            }
        }
    }
    if copied == 0 {
        return body;
    }
    formatted.push_str(&body[copied..]);
    formatted
}

fn parse_section_header(line: &str) -> Option<(SectionKind, &str)> {
    let trimmed = line.trim_start();
    let (label, rest) = if let Some(after_open) = trimmed.strip_prefix("**") {
        if let Some((inner, after_close)) = after_open.split_once("**:") {
            (inner, after_close)
        } else if let Some((inner, after_close)) = after_open.split_once(":**") {
            (inner, after_close)
        } else {
            return None;
        }
    } else {
        trimmed.split_once(':')?
    };

    let kind = match label.trim().to_ascii_lowercase().as_str() {
        "what" => SectionKind::What,
        "why" => SectionKind::Why,
        "where" => SectionKind::Where,
        "learned" => SectionKind::Learned,
        _ => return None,
    };
    Some((kind, rest))
}

/// What the Memory screen opens on: a project's memories, and one of them
/// selected (its detail shown) when known.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoryTarget {
    pub project: Option<String>,
    pub observation: Option<i64>,
}

/// gentle-engram's session status (key `engram`, `🧠 <project> · <state>`)
/// as a place in the Memory screen: the project it names (`unknown` is
/// none) and, after a save, update, read or review, that observation.
/// A deleted one or a saved prompt is no observation to show. `None` for
/// any other text, `🧠 memory disabled` included.
pub fn status_target(status: &str) -> Option<MemoryTarget> {
    let (project, state) = status.trim().strip_prefix('🧠')?.split_once(" · ")?;
    let project = project.trim();
    let observation = ["saved #", "updated #", "observation #", "reviewed #"]
        .iter()
        .find_map(|verb| state.trim().strip_prefix("✓ ")?.strip_prefix(verb))
        .and_then(|id| id.parse().ok());
    Some(MemoryTarget {
        project: (!project.is_empty() && project != "unknown").then(|| project.to_string()),
        observation,
    })
}

/// The interface-text key for the state words gentle-engram writes in its
/// status (`ready`, `✓ saved #42`, `✓ 3 results`) and the part the text
/// takes at its `{}` (`42`, `3`; empty for `ready`), for showing the state in
/// the interface language. `None` for a state this does not know: the status
/// is shown as sent.
pub fn state_text(state: &str) -> Option<(&'static str, &str)> {
    let state = state.trim();
    if state == "ready" {
        return Some(("session.activity.memory_state.ready", ""));
    }
    let done = state.strip_prefix("✓ ")?;
    for (verb, key) in [
        ("saved #", "session.activity.memory_state.saved"),
        ("updated #", "session.activity.memory_state.updated"),
        ("observation #", "session.activity.memory_state.observation"),
        ("reviewed #", "session.activity.memory_state.reviewed"),
        ("deleted #", "session.activity.memory_state.deleted"),
        ("prompt #", "session.activity.memory_state.prompt"),
    ] {
        if let Some(id) = done.strip_prefix(verb) {
            return Some((key, id));
        }
    }
    let count = done.strip_suffix(" results")?;
    count
        .parse::<u32>()
        .ok()
        .map(|_| ("session.activity.memory_state.results", count))
}

#[cfg(test)]
mod tests {
    use super::{
        ContentSection, MemoryTarget, ProjectSummary, SectionKind, parse_observations,
        parse_projects, parse_sections, recent_page, state_text, status_target,
    };

    /// `/projects` lists each project with its memory count, most memories
    /// first (ties by name); a project without a name is left out, one
    /// without a count has none, and an answer without the list lists none.
    #[test]
    fn projects_parse_most_memories_first() {
        let value = serde_json::json!({"count": 5, "projects": [
            {"name": "shop", "observation_count": 3, "session_count": 1,
             "prompt_count": 2, "directories": ["/w/shop"]},
            {"name": "gentle-ai", "observation_count": 14092},
            {"name": "api", "observation_count": 3},
            {"name": "empty"},
            {"observation_count": 9},
            {"name": "", "observation_count": 9},
        ]});
        let project = |name: &str, memories| ProjectSummary {
            name: name.into(),
            memories,
        };
        assert_eq!(
            parse_projects(value),
            [
                project("gentle-ai", 14092),
                project("api", 3),
                project("shop", 3),
                project("empty", 0),
            ]
        );
        assert!(parse_projects(serde_json::json!({"error": "x"})).is_empty());
        assert!(parse_projects(serde_json::json!([{"name": "shop"}])).is_empty());
    }

    #[test]
    fn known_states_map_to_text_keys_with_what_follows_the_word() {
        assert_eq!(
            state_text("ready"),
            Some(("session.activity.memory_state.ready", ""))
        );
        assert_eq!(
            state_text("✓ saved #42"),
            Some(("session.activity.memory_state.saved", "42"))
        );
        assert_eq!(
            state_text("✓ 3 results"),
            Some(("session.activity.memory_state.results", "3"))
        );
        assert_eq!(
            state_text("✓ saved #"),
            Some(("session.activity.memory_state.saved", ""))
        );
        assert_eq!(state_text("starting"), None);
    }

    /// Each state word has its text in both languages, and English text
    /// rebuilds the state exactly as gentle-engram sent it.
    #[test]
    fn state_texts_exist_in_both_languages_and_english_is_the_original() {
        let catalog = crate::locale::Catalog::builtin();
        for state in [
            "ready",
            "✓ saved #42",
            "✓ updated #7",
            "✓ observation #3",
            "✓ reviewed #9",
            "✓ deleted #4",
            "✓ prompt #5",
            "✓ 3 results",
        ] {
            let (key, part) = state_text(state).expect(state);
            assert_eq!(
                catalog.lookup("en", key).unwrap().replace("{}", part),
                state
            );
            assert_ne!(catalog.lookup("es", key), None, "{key}");
        }
        assert_eq!(
            catalog.lookup("es", state_text("ready").unwrap().0),
            Some("listo")
        );
        assert_eq!(state_text("✓ many results"), None);
    }

    #[test]
    fn observations_and_search_results_parse() {
        // `/search` returns SearchResult = Observation + rank, flattened.
        let value = serde_json::json!([
            {"id": 7, "sync_id": "s", "session_id": "x", "type": "decision", "title": "Use GPUI", "content": "Because…",
             "project": "gentle-shell-gpui", "scope": "project", "topic_key": "arch/ui", "revision_count": 2,
             "duplicate_count": 0, "created_at": "2026-11-06T10:00:00Z", "updated_at": "2026-11-06T10:05:00Z", "rank": -1.5},
            {"unexpected": true}
        ]);
        let items = parse_observations(value);
        assert_eq!(items.len(), 1);
        assert_eq!(
            (
                items[0].id,
                items[0].kind.as_str(),
                items[0].topic_key.as_deref()
            ),
            (7, "decision", Some("arch/ui"))
        );
        assert!(parse_observations(serde_json::json!({"error": "x"})).is_empty());
    }

    #[test]
    fn a_recent_page_shows_what_was_asked_and_knows_if_more_remain() {
        let rows = |n: i64| -> Vec<_> {
            parse_observations(serde_json::Value::Array(
                (1..=n).map(|id| serde_json::json!({ "id": id })).collect(),
            ))
        };
        let ids = |(items, more): (Vec<super::Observation>, bool)| {
            (items.iter().map(|o| o.id).collect::<Vec<_>>(), more)
        };
        // The probe row past the page is not shown, and says there's more.
        assert_eq!(ids(recent_page(rows(3), 2)), (vec![1, 2], true));
        // Exactly a page, or less, is the end.
        assert_eq!(ids(recent_page(rows(2), 2)), (vec![1, 2], false));
        assert_eq!(ids(recent_page(rows(1), 2)), (vec![1], false));
    }

    #[test]
    fn engram_status_points_at_its_project_and_observation() {
        let target = |project: Option<&str>, observation| {
            Some(MemoryTarget {
                project: project.map(str::to_string),
                observation,
            })
        };
        assert_eq!(
            status_target("🧠 gentle-shell-gpui · ✓ saved #42"),
            target(Some("gentle-shell-gpui"), Some(42))
        );
        assert_eq!(
            status_target("🧠 app · ✓ updated #7"),
            target(Some("app"), Some(7))
        );
        assert_eq!(
            status_target("🧠 app · ✓ observation #3"),
            target(Some("app"), Some(3))
        );
        assert_eq!(
            status_target("🧠 app · ✓ reviewed #9"),
            target(Some("app"), Some(9))
        );
        // Gone or not an observation: the project's memories.
        assert_eq!(
            status_target("🧠 app · ✓ deleted #4"),
            target(Some("app"), None)
        );
        assert_eq!(
            status_target("🧠 app · ✓ prompt #5"),
            target(Some("app"), None)
        );
        assert_eq!(
            status_target("🧠 app · ✓ 3 results"),
            target(Some("app"), None)
        );
        assert_eq!(status_target("🧠 app · ready"), target(Some("app"), None));
        assert_eq!(status_target("🧠 app · save…"), target(Some("app"), None));
        assert_eq!(status_target("🧠 unknown · offline"), target(None, None));
        assert_eq!(status_target("🧠 memory disabled"), None);
        assert_eq!(status_target("server ready"), None);
    }

    /// Each section's label is named in both languages, and English keeps
    /// the word it showed before (the header Engram's format writes).
    #[test]
    fn section_labels_exist_in_both_languages_and_english_is_the_original() {
        let catalog = crate::locale::Catalog::builtin();
        for (kind, label) in [
            (SectionKind::What, "What"),
            (SectionKind::Why, "Why"),
            (SectionKind::Where, "Where"),
            (SectionKind::Learned, "Learned"),
        ] {
            assert_eq!(catalog.lookup("en", kind.label_key()), Some(label));
            assert_ne!(
                catalog.lookup("es", kind.label_key()),
                None,
                "{}",
                kind.label_key()
            );
        }
        assert_eq!(
            catalog.lookup("es", SectionKind::What.label_key()),
            Some("Qué")
        );
    }

    #[test]
    fn structured_sections_parse_bold_and_plain_headers() {
        let input = "\
**What**: Fixed N+1 query in UserList.
**Why**: N+1 caused 200ms overhead
on every page load.
**Where:** internal/repo/user_list.go
Learned: preload() avoids the N+1.";

        let sections = parse_sections(input).expect("should parse structured sections");
        assert_eq!(
            sections,
            vec![
                ContentSection {
                    kind: SectionKind::What,
                    body: "Fixed N+1 query in UserList.".to_string(),
                },
                ContentSection {
                    kind: SectionKind::Why,
                    body: "N+1 caused 200ms overhead\non every page load.".to_string(),
                },
                ContentSection {
                    kind: SectionKind::Where,
                    body: "internal/repo/user_list.go".to_string(),
                },
                ContentSection {
                    kind: SectionKind::Learned,
                    body: "preload() avoids the N+1.".to_string(),
                },
            ]
        );
    }

    #[test]
    fn memory_detail_separates_topic_labels_but_preserves_other_markdown() {
        let body = "Intro with **ordinary emphasis**. **Decisions:** Keep it.\n**Fact-check**: Verified.\n\n- Keep **Note:** in a list.\n\n`**Example:**` stays code.\n\n```md\nText **Example:** literal.\n```";
        let sections = parse_sections(&format!("**Why:** {body}")).unwrap();
        assert_eq!(
            sections[0].body,
            "Intro with **ordinary emphasis**.\n\n**Decisions:** Keep it.\n\n**Fact-check**: Verified.\n\n- Keep **Note:** in a list.\n\n`**Example:**` stays code.\n\n```md\nText **Example:** literal.\n```"
        );
    }

    #[test]
    fn freeform_markdown_falls_back_to_none() {
        assert_eq!(
            parse_sections("## Goal\nWorking on memory view\n\n- item 1"),
            None
        );
        assert_eq!(parse_sections("Intro line\n**What**: something"), None);
        assert_eq!(parse_sections("   \n  "), None);
    }
}
