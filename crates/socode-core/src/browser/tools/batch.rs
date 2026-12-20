//! `browser_batch`: several page actions in one call and one turn of the
//! page's queue, so a form or a sign-in costs the agent one call instead of
//! one per field.
//!
//! Every step is checked before any runs. A step runs as its own tool
//! does, and says what it did; only the last step's answer keeps the
//! snapshot lines that changed. The batch stops at the first step that
//! fails, at a JavaScript dialog, and when the user takes control.

use serde_json::{json, Value};

use super::{act, expect_url, invalid, login, nav, observe, read, schema, Ctx, Reply};
use crate::browser::{Content, ToolOutput};

/// A batch runs at most this many steps...
pub const MAX_STEPS: usize = 50;
/// ...within this long.
pub const BATCH_MS: u64 = 120_000;

/// The tools a step may name, without `browser_`.
pub const STEP_TOOLS: &[&str] = &[
    "click",
    "fill",
    "fill_login",
    "type",
    "press",
    "scroll",
    "wait",
    "goto",
    "back",
    "forward",
    "reload",
    "query",
    "snapshot",
    "page_read",
];

/// The full tool name of a step's `tool` (`fill` or `browser_fill`).
fn step_tool(name: &str) -> Option<&'static str> {
    let short = name.trim().strip_prefix("browser_").unwrap_or(name.trim());
    STEP_TOOLS.iter().find(|t| **t == short)?;
    schema::names().find(|n| n.strip_prefix("browser_") == Some(short))
}

/// The steps as `(tool, arguments)`, or why one is wrong.
fn parse(args: &Value) -> Result<Vec<(&'static str, Value)>, ToolOutput> {
    let Some(steps) = args.get("steps").and_then(Value::as_array) else {
        return Err(invalid("steps is required: an array of steps"));
    };
    if steps.is_empty() || steps.len() > MAX_STEPS {
        return Err(invalid(format!(
            "steps must hold 1 to {MAX_STEPS} steps, not {}",
            steps.len()
        )));
    }
    steps
        .iter()
        .enumerate()
        .map(|(index, step)| {
            let at = |message: String| invalid(format!("step {}: {message}", index + 1));
            let Some(object) = step.as_object() else {
                return Err(at("a step is an object with tool".into()));
            };
            let Some(name) = object.get("tool").and_then(Value::as_str) else {
                return Err(at("a step needs tool".into()));
            };
            let Some(tool) = step_tool(name) else {
                return Err(at(format!(
                    "{name} cannot run in a batch; steps are {}",
                    STEP_TOOLS.join(", ")
                )));
            };
            let mut step = object.clone();
            step.remove("tool");
            if step.contains_key("page") {
                return Err(at("give page on the batch, not on a step".into()));
            }
            let known = schema::properties(tool);
            if let Some(key) = step.keys().find(|key| known.get(key.as_str()).is_none()) {
                return Err(at(format!("{tool} has no argument {key}")));
            }
            if let Some(key) = schema::required(tool)
                .iter()
                .find(|key| !step.contains_key(**key))
            {
                return Err(at(format!("{tool} needs {key}")));
            }
            Ok((tool, Value::Object(step)))
        })
        .collect()
}

/// Runs one step as its tool would.
async fn step(ctx: &Ctx, tool: &str, args: &Value) -> Reply {
    match tool {
        "browser_click" => act::click(ctx, args).await,
        "browser_fill" => act::fill(ctx, args).await,
        "browser_fill_login" => login::fill_login(ctx, args).await,
        "browser_type" => act::type_text(ctx, args).await,
        "browser_press" => act::press(ctx, args).await,
        "browser_scroll" => act::scroll(ctx, args).await,
        "browser_wait" => nav::wait(ctx, args).await,
        "browser_goto" => nav::goto(ctx, args).await,
        "browser_back" => nav::history(ctx, -1).await,
        "browser_forward" => nav::history(ctx, 1).await,
        "browser_reload" => nav::reload(ctx).await,
        "browser_query" => observe::query(ctx, args).await,
        "browser_snapshot" => observe::snapshot(ctx, args).await,
        "browser_page_read" => read::page_read(ctx, args).await,
        _ => Err(invalid(format!("there is no step {tool}"))),
    }
}

fn text_of(output: &ToolOutput) -> String {
    output
        .content
        .iter()
        .filter_map(|c| match c {
            Content::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A step's answer without the snapshot lines that changed: those of the
/// next steps would only repeat them.
fn short(text: &str) -> &str {
    match text.find("\nThe page changed (") {
        Some(end) => &text[..end],
        None => text,
    }
}

pub async fn batch(ctx: &Ctx, args: &Value) -> Reply {
    let steps = parse(args)?;
    let total = steps.len();
    let started = std::time::Instant::now();
    let mut lines: Vec<String> = Vec::new();
    let summary = |lines: &[String]| {
        if lines.is_empty() {
            String::new()
        } else {
            format!("\n{}", lines.join("\n"))
        }
    };
    for (index, (tool, step_args)) in steps.iter().enumerate() {
        let number = index + 1;
        let name = tool.strip_prefix("browser_").unwrap_or(tool);
        let stop = |code: &str, why: String, lines: &[String]| {
            ToolOutput::error(
                code,
                format!(
                    "{why}; step {number} of {total} ({name}) and those after it did not run.{}",
                    summary(lines)
                ),
            )
        };
        if started.elapsed().as_millis() as u64 >= BATCH_MS - 5_000 {
            return Err(stop(
                "browser_timeout",
                "the batch ran out of time".into(),
                &lines,
            ));
        }
        if let Some(control) = ctx.page.user_control() {
            let seconds = control.resumes_in.as_secs_f64().ceil().max(1.0);
            return Err(stop(
                "browser_user_control",
                format!(
                    "the user took control of page {}; it comes back to you in {seconds} s if they stop",
                    ctx.id
                ),
                &lines,
            ));
        }
        if let Err(mismatch) = expect_url(&*ctx.page, step_args) {
            let mut out = mismatch;
            if let Some(Content::Text(text)) = out.content.first_mut() {
                text.push_str(&format!(
                    " (step {number} of {total}, {name}; the steps after it did not run){}",
                    summary(&lines)
                ));
            }
            return Err(out);
        }
        let last = number == total;
        match step(ctx, tool, step_args).await {
            Ok(output) => {
                let text = text_of(&output);
                let said = if last { text.as_str() } else { short(&text) };
                lines.push(format!("{number}. {said}"));
                if ctx.page.dialog().is_some() && !last {
                    lines.push(format!(
                        "The steps after {number} did not run: answer the dialog with browser_dialog, then go on."
                    ));
                    break;
                }
            }
            Err(output) => {
                let error = text_of(&output);
                let mut out = ToolOutput {
                    content: vec![Content::Text(format!(
                        "{error}\nStep {number} of {total} ({name}) failed; the steps after it did not run.{}",
                        if lines.is_empty() {
                            String::new()
                        } else {
                            format!(" Steps before it ran:{}", summary(&lines))
                        }
                    ))],
                    is_error: true,
                };
                // Pictures a failed step may carry stay with it.
                out.content.extend(
                    output
                        .content
                        .into_iter()
                        .filter(|c| !matches!(c, Content::Text(_))),
                );
                return Err(out);
            }
        }
    }
    Ok(ToolOutput::text(format!(
        "Ran {} of {total} steps.\n{}",
        lines
            .iter()
            .filter(|l| l.chars().next().is_some_and(|c| c.is_ascii_digit()))
            .count(),
        lines.join("\n")
    )))
}

/// The step names as the schema lists them.
pub fn step_enum() -> Value {
    json!(STEP_TOOLS)
}
