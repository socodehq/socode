//! What an agent is told about the tools its project leaves out. A project
//! without a shared data source or a sprint board gets no server for them
//! ([`crate::db_bridge::environment`], [`crate::sprint_bridge::environment`]),
//! so without this an agent asked about them could not say where they are.
use crate::{agent::Settings, db_bridge, sprint_bridge};
use std::collections::HashMap;

/// Adds the note to the session's instructions. Called once the environment
/// holds every bridge the turn reaches.
pub fn mention(settings: &mut Settings) {
    let Some(note) = note(&settings.environment) else {
        return;
    };
    settings.extra_instructions = Some(match settings.extra_instructions.take() {
        Some(own) if !own.trim().is_empty() => format!("{own}\n\n{note}"),
        _ => note,
    });
}

fn note(environment: &HashMap<String, String>) -> Option<String> {
    let mut missing = Vec::new();
    if !db_bridge::configured(environment) {
        missing.push("database connections (the Database view, with agent access on)");
    }
    if !sprint_bridge::configured(environment) {
        missing.push("a sprint board (Settings → Integrations → Project board)");
    }
    (!missing.is_empty()).then(|| {
        format!(
            "Not set up in SOCode for this project, so you have no tools for it: {}. When the \
             user asks for it, first tell them where to set it up; other ways they want are fine.",
            missing.join("; ")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bridge(name: &str) -> impl Iterator<Item = (String, String)> + '_ {
        ["ENDPOINT", "TOKEN", "SESSION", "EXECUTABLE"]
            .into_iter()
            .map(move |key| (format!("SOCODE_{name}_{key}"), "/unused".to_owned()))
    }

    #[test]
    fn only_what_the_project_lacks_is_mentioned() {
        let mut settings = Settings::default();
        mention(&mut settings);
        let told = settings.extra_instructions.take().unwrap();
        assert!(told.contains("Database view"), "{told}");
        assert!(told.contains("sprint board"), "{told}");

        // Next to the session's own instructions, and not about what is there.
        settings.environment.extend(bridge("DB"));
        settings.extra_instructions = Some("Be brief.".into());
        mention(&mut settings);
        let told = settings.extra_instructions.take().unwrap();
        assert!(told.starts_with("Be brief.\n\n"), "{told}");
        assert!(!told.contains("Database view"), "{told}");
        assert!(told.contains("sprint board"), "{told}");

        settings.environment.extend(bridge("SPRINT"));
        mention(&mut settings);
        assert_eq!(settings.extra_instructions, None);
    }
}
