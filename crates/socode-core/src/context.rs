//! Context-window accounting, matching sessions/model/contextUsage.ts.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub used: u64,
    pub window: Option<u64>,
}
impl Usage {
    pub fn ratio(self) -> Option<f32> {
        self.window
            .filter(|w| *w > 0)
            .map(|w| (self.used as f64 / w as f64).min(1.) as f32)
    }
    pub fn merge(&mut self, used: Option<u64>, window: Option<u64>) {
        if let Some(used) = used {
            self.used = used;
        }
        if let Some(window) = window.filter(|w| *w > 0) {
            self.window = Some(window);
        }
    }
}

/// `used` as a share of `limit`, above 1 past the limit; `None` without a
/// limit.
pub fn share(used: u64, limit: Option<u64>) -> Option<f32> {
    limit
        .filter(|limit| *limit > 0)
        .map(|limit| (used as f64 / limit as f64) as f32)
}

/// What the agent itself says its context holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub used: u64,
    pub limit: u64,
    /// Where auto-compact runs; `None` when it is off.
    pub threshold: Option<u64>,
    pub categories: Vec<Category>,
    pub memory_files: Vec<Entry>,
    pub agents: Vec<Entry>,
    pub skills: Vec<Entry>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Category {
    pub id: String,
    pub name: String,
    pub tokens: u64,
    pub kind: CategoryKind,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CategoryKind {
    Used,
    Free,
    Buffer,
    /// Loaded only when needed; no part of what is used.
    Deferred,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub tokens: u64,
}
impl Report {
    /// Reads Claude Code's answer to `get_context_usage`.
    pub fn from_claude(answer: &Value) -> Option<Self> {
        let used = answer["totalTokens"].as_u64()?;
        let most = answer["maxTokens"].as_u64().filter(|most| *most > 0)?;
        // The lower limit "auto" gives the next request.
        let limit = answer["autoWindowAhead"]
            .as_u64()
            .filter(|ahead| *ahead > 0)
            .unwrap_or(most);
        let mut categories: Vec<Category> = answer["categories"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| {
                Some(Category {
                    id: row["id"].as_str()?.into(),
                    name: row["name"].as_str()?.into(),
                    tokens: row["tokens"].as_u64()?,
                    kind: match row["kind"].as_str()? {
                        "used" => CategoryKind::Used,
                        "free" => CategoryKind::Free,
                        "buffer" => CategoryKind::Buffer,
                        "deferred" => CategoryKind::Deferred,
                        _ => return None,
                    },
                })
            })
            .collect();
        let sum = |categories: &[Category], kind: CategoryKind| -> u64 {
            categories
                .iter()
                .filter(|row| row.kind == kind && row.id != "messages")
                .map(|row| row.tokens)
                .sum()
        };
        // Past the limit Claude cuts this row to what still fits.
        let messages = used.saturating_sub(sum(&categories, CategoryKind::Used));
        let free = limit
            .saturating_sub(used)
            .saturating_sub(sum(&categories, CategoryKind::Buffer));
        for row in &mut categories {
            match row.id.as_str() {
                "messages" => row.tokens = row.tokens.max(messages),
                "free_space" if limit != most => row.tokens = free,
                _ => {}
            }
        }
        Some(Self {
            used,
            limit,
            threshold: answer["autoCompactThreshold"]
                .as_u64()
                .filter(|_| answer["isAutoCompactEnabled"] == true)
                .map(|threshold| threshold.saturating_sub(most.saturating_sub(limit))),
            categories,
            memory_files: entries(&answer["memoryFiles"], "path"),
            agents: entries(&answer["agents"], "agentType"),
            skills: entries(&answer["skills"]["skillFrontmatter"], "name"),
        })
    }
}

/// The largest first.
fn entries(rows: &Value, name: &str) -> Vec<Entry> {
    let mut entries: Vec<Entry> = rows
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            Some(Entry {
                name: row[name].as_str()?.into(),
                tokens: row["tokens"].as_u64()?,
            })
        })
        .collect();
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.tokens));
    entries
}

pub fn claude_used(usage: &Value) -> Option<u64> {
    let used = [
        "input_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
        "output_tokens",
    ]
    .iter()
    .map(|key| usage[key].as_u64().unwrap_or(0))
    .sum();
    (used > 0).then_some(used)
}

pub fn format_tokens(count: u64) -> String {
    let (value, suffix) = if count >= 1_000_000 {
        (count as f64 / 1_000_000., "M")
    } else if count >= 1000 {
        (count as f64 / 1000., "K")
    } else {
        return count.to_string();
    };
    if value < 10. {
        format!(
            "{}{suffix}",
            format!("{value:.1}")
                .trim_end_matches('0')
                .trim_end_matches('.')
        )
    } else {
        format!("{value:.0}{suffix}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn answer(total: u64, limit: u64, messages: u64, free: u64) -> Value {
        json!({
            "categories": [
                {"id":"system_prompt","name":"System prompt","tokens":2000,"kind":"used"},
                {"id":"system_tools","name":"System tools","tokens":8000,"kind":"used"},
                {"id":"system_tools_deferred","name":"System tools (deferred)","tokens":11000,"kind":"deferred"},
                {"id":"messages","name":"Messages","tokens":messages,"kind":"used"},
                {"id":"autocompact_buffer","name":"Autocompact buffer","tokens":33000,"kind":"buffer"},
                {"id":"free_space","name":"Free space","tokens":free,"kind":"free"},
                {"id":"later","name":"Later","tokens":5,"kind":"new"}
            ],
            "totalTokens": total,
            "maxTokens": limit,
            "autoCompactThreshold": limit - 33000,
            "isAutoCompactEnabled": true,
            "memoryFiles": [{"path":"/a/CLAUDE.md","tokens":10},{"path":"/b/CLAUDE.md","tokens":700}],
            "agents": [{"agentType":"reviewer","tokens":40}],
            "skills": {"skillFrontmatter":[{"name":"small","tokens":1},{"name":"large","tokens":90}]}
        })
    }
    fn tokens(report: &Report, id: &str) -> Option<u64> {
        report
            .categories
            .iter()
            .find(|row| row.id == id)
            .map(|row| row.tokens)
    }
    fn entry(name: &str, tokens: u64) -> Entry {
        Entry {
            name: name.into(),
            tokens,
        }
    }

    #[test]
    fn the_share_is_of_the_selected_limit() {
        let near = |share: Option<f32>, wanted: f32| (share.unwrap() - wanted).abs() < 0.001;
        assert!(near(share(365_000, Some(400_000)), 0.9125));
        assert!(near(share(365_000, Some(1_000_000)), 0.365));
        assert!(near(share(365_000, Some(300_000)), 1.2167));
        assert_eq!(share(365_000, None), None);
        assert_eq!(share(365_000, Some(0)), None);
    }

    #[test]
    fn a_report_is_what_claude_says() {
        let report = Report::from_claude(&answer(60_000, 400_000, 50_000, 307_000)).unwrap();
        assert_eq!((report.used, report.limit), (60_000, 400_000));
        assert_eq!(report.threshold, Some(367_000));
        assert_eq!(tokens(&report, "messages"), Some(50_000));
        assert_eq!(tokens(&report, "free_space"), Some(307_000));
        assert_eq!(report.categories[2].kind, CategoryKind::Deferred);
        assert_eq!(tokens(&report, "later"), None);
        assert_eq!(
            report.memory_files,
            [entry("/b/CLAUDE.md", 700), entry("/a/CLAUDE.md", 10)]
        );
        assert_eq!(report.agents, [entry("reviewer", 40)]);
        assert_eq!(report.skills, [entry("large", 90), entry("small", 1)]);
    }

    #[test]
    fn messages_hold_the_rest_of_the_total_above_the_limit() {
        let report = Report::from_claude(&answer(349_005, 300_000, 257_000, 0)).unwrap();
        assert_eq!((report.used, report.limit), (349_005, 300_000));
        assert_eq!(tokens(&report, "messages"), Some(339_005));
        assert_eq!(tokens(&report, "free_space"), Some(0));
        let used: u64 = report
            .categories
            .iter()
            .filter(|row| row.kind == CategoryKind::Used)
            .map(|row| row.tokens)
            .sum();
        assert_eq!(used, report.used);
    }

    #[test]
    fn the_lower_limit_auto_is_about_to_use_counts() {
        let mut answer = answer(60_000, 1_000_000, 50_000, 907_000);
        answer["autoWindowAhead"] = json!(400_000);
        let report = Report::from_claude(&answer).unwrap();
        assert_eq!(report.limit, 400_000);
        assert_eq!(report.threshold, Some(367_000));
        assert_eq!(tokens(&report, "free_space"), Some(307_000));
    }

    #[test]
    fn without_auto_compact_there_is_no_threshold() {
        let mut answer = answer(60_000, 400_000, 50_000, 307_000);
        answer["isAutoCompactEnabled"] = json!(false);
        assert_eq!(Report::from_claude(&answer).unwrap().threshold, None);
    }

    #[test]
    fn a_missing_breakdown_stays_missing() {
        assert_eq!(
            Report::from_claude(&json!({"totalTokens":5,"maxTokens":10})),
            Some(Report {
                used: 5,
                limit: 10,
                ..Report::default()
            })
        );
        assert_eq!(Report::from_claude(&json!({"totalTokens":5})), None);
        assert_eq!(
            Report::from_claude(&json!({"totalTokens":5,"maxTokens":0})),
            None
        );
        assert_eq!(Report::from_claude(&json!({"maxTokens":10})), None);
        assert_eq!(Report::from_claude(&Value::Null), None);
    }
}
