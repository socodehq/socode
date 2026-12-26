//! A MongoDB explain as the plan tree the view draws: the winning plan's
//! stages, with what each returned and how long it took when the statement
//! was measured. The server gives no costs.

use super::value;
use crate::db::conn::DbError;
use crate::db::plan::{Actual, Plan, PlanNode};
use mongodb::bson::{Bson, Document};

fn number(doc: &Document, key: &str) -> Option<f64> {
    match doc.get(key)? {
        Bson::Int32(n) => Some(f64::from(*n)),
        Bson::Int64(n) => Some(*n as f64),
        Bson::Double(n) => Some(*n),
        _ => None,
    }
}

/// What a stage says of itself, as label and field.
const DETAILS: [(&str, &str); 15] = [
    ("Filter", "filter"),
    ("Filter", "parsedQuery"),
    ("Index bounds", "indexBounds"),
    ("Key pattern", "keyPattern"),
    ("Direction", "direction"),
    ("Sort key", "sortPattern"),
    ("Sort method", "type"),
    ("Projection", "transformBy"),
    ("Limit", "limitAmount"),
    ("Skip", "skipAmount"),
    ("Keys examined", "keysExamined"),
    ("Keys examined", "totalKeysExamined"),
    ("Documents examined", "docsExamined"),
    ("Documents examined", "totalDocsExamined"),
    ("Shard", "shardName"),
];

fn details(stage: &Document) -> Vec<(String, String)> {
    (DETAILS.iter())
        .filter_map(|(label, key)| {
            let value = stage.get(*key)?;
            if matches!(value, Bson::Document(d) if d.is_empty()) {
                return None;
            }
            Some(((*label).to_owned(), value::cell(value)?))
        })
        .collect()
}

fn actual(stage: &Document) -> Option<Actual> {
    Some(Actual {
        startup_ms: 0.,
        total_ms: number(stage, "executionTimeMillisEstimate")?,
        rows: number(stage, "nReturned").unwrap_or(0.),
        loops: 1.,
    })
}

/// A stage and what feeds it.
fn stage(doc: &Document, next: &mut usize) -> PlanNode {
    // The slot-based engine wraps the plan it was made from.
    if let (false, Ok(inner)) = (doc.contains_key("stage"), doc.get_document("queryPlan")) {
        return stage(inner, next);
    }
    let name = doc.get_str("stage").unwrap_or("UNKNOWN").to_owned();
    let mut node = PlanNode::named(next, name);
    node.target = doc.get_str("indexName").ok().map(|i| format!("using {i}"));
    node.details = details(doc);
    node.actual = actual(doc);
    for key in [
        "inputStage",
        "outerStage",
        "innerStage",
        "thenStage",
        "elseStage",
    ] {
        if let Ok(input) = doc.get_document(key) {
            node.children.push(stage(input, next));
        }
    }
    for input in doc.get_array("inputStages").into_iter().flatten() {
        if let Bson::Document(input) = input {
            node.children.push(stage(input, next));
        }
    }
    for shard in doc.get_array("shards").into_iter().flatten() {
        let Bson::Document(shard) = shard else {
            continue;
        };
        let plan =
            (shard.get_document("executionStages")).or_else(|_| shard.get_document("winningPlan"));
        if let Ok(plan) = plan {
            let mut child = stage(plan, next);
            if let Ok(name) = shard.get_str("shardName") {
                child.subplan = Some(format!("Shard {name}"));
            }
            node.children.push(child);
        }
    }
    node
}

/// The stages of one query, measured ones when the reply has them.
fn query(reply: &Document, next: &mut usize) -> Option<PlanNode> {
    let planner = reply.get_document("queryPlanner").ok();
    let stats = reply.get_document("executionStats").ok();
    // The slot-based engine measures stages of its own, which do not match
    // the plan: only the whole is taken from there.
    let classic = |s: &&Document| {
        let has_slots = |d: &Document| {
            planner
                .and_then(|p| p.get_document("winningPlan").ok())
                .is_some_and(|w| w.contains_key("slotBasedPlan"))
                || d.get("explainVersion").and_then(Bson::as_str) == Some("2")
        };
        !has_slots(reply) && !has_slots(s)
    };
    let measured = (stats.filter(classic)).and_then(|s| s.get_document("executionStages").ok());
    let plan = measured.or_else(|| planner?.get_document("winningPlan").ok())?;
    let mut node = stage(plan, next);
    if let (None, Some(stats)) = (node.actual, stats) {
        node.actual = number(stats, "executionTimeMillis").map(|total_ms| Actual {
            startup_ms: 0.,
            total_ms,
            rows: number(stats, "nReturned").unwrap_or(0.),
            loops: 1.,
        });
        node.details.extend(details(stats));
    }
    if let Some(planner) = planner {
        if let Ok(ns) = planner.get_str("namespace") {
            // The stage that reads the collection is the deepest one.
            let mut leaf = &mut node;
            while !leaf.children.is_empty() {
                leaf = &mut leaf.children[0];
            }
            let on = match leaf.target.take() {
                Some(target) => format!("{target} on {ns}"),
                None => format!("on {ns}"),
            };
            leaf.target = Some(on);
        }
        let rejected = planner.get_array("rejectedPlans").map_or(0, Vec::len);
        if rejected > 0 {
            node.details
                .push(("Rejected plans".into(), rejected.to_string()));
        }
    }
    Some(node)
}

/// A pipeline: each stage is fed by the one before it.
fn pipeline(stages: &[Bson], next: &mut usize) -> Option<PlanNode> {
    let mut last: Option<PlanNode> = None;
    for item in stages {
        let Bson::Document(item) = item else {
            continue;
        };
        let Some((name, spec)) = item.iter().next() else {
            continue;
        };
        let mut node = match spec {
            Bson::Document(cursor) if name == "$cursor" => match query(cursor, next) {
                Some(node) => node,
                None => PlanNode::named(next, name.clone()),
            },
            _ => {
                let mut node = PlanNode::named(next, name.clone());
                if let Some(text) = value::cell(spec) {
                    node.details.push(("Stage".into(), text));
                }
                node
            }
        };
        if let Some(measured) = actual(item) {
            node.actual = Some(measured);
        }
        node.children.extend(last.take());
        last = Some(node);
    }
    last
}

fn any(reply: &Document, next: &mut usize) -> Option<PlanNode> {
    if let Ok(stages) = reply.get_array("stages") {
        return pipeline(stages, next);
    }
    if let Ok(shards) = reply.get_document("shards") {
        let mut root = PlanNode::named(next, "SHARD_MERGE".into());
        for (name, shard) in shards {
            let plan = shard.as_document().and_then(|shard| any(shard, next));
            if let Some(mut plan) = plan {
                plan.subplan = Some(format!("Shard {name}"));
                root.children.push(plan);
            }
        }
        return Some(root);
    }
    query(reply, next)
}

/// Numbers the steps in reading order; a pipeline is built from its end.
fn renumber(node: &mut PlanNode, next: &mut usize) {
    node.id = *next;
    *next += 1;
    for child in &mut node.children {
        renumber(child, next);
    }
}

fn measured_below(node: &PlanNode) -> bool {
    (node.children.iter()).all(|c| c.actual.is_some() && measured_below(c))
}

pub(super) fn tree(reply: &Document) -> Result<Plan, DbError> {
    let mut root =
        any(reply, &mut 0).ok_or_else(|| DbError::plain("The server's plan has no stages"))?;
    renumber(&mut root, &mut 0);
    let analyzed = root.actual.is_some();
    let total = (reply.get_document("executionStats").ok())
        .and_then(|s| number(s, "executionTimeMillis"))
        .or_else(|| root.actual.map(|a| a.total_ms));
    Ok(Plan {
        planning_ms: None,
        execution_ms: total.filter(|_| analyzed),
        analyzed,
        costs: false,
        step_times: analyzed && measured_below(&root),
        raw: Some(value::pretty(&Bson::Document(reply.clone()))),
        root,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::bson::doc;

    #[test]
    fn a_find_is_its_winning_plan_with_what_was_measured() {
        let planned = doc! {
            "queryPlanner": {
                "namespace": "shop.users",
                "winningPlan": { "stage": "FETCH", "filter": { "a": { "$gt": 1 } },
                    "inputStage": { "stage": "IXSCAN", "indexName": "a_1", "keyPattern": { "a": 1 } } },
                "rejectedPlans": [{}],
            },
        };
        let plan = tree(&planned).unwrap();
        assert!(!plan.analyzed && !plan.costs && !plan.step_times);
        assert_eq!(plan.root.operation, "FETCH");
        assert_eq!(plan.root.details[1], ("Rejected plans".into(), "1".into()));
        assert_eq!(
            plan.root.children[0].title(),
            "IXSCAN using a_1 on shop.users"
        );
        let mut measured = planned.clone();
        measured.insert(
            "executionStats",
            doc! { "executionTimeMillis": 12, "nReturned": 3, "executionStages": {
                "stage": "FETCH", "nReturned": 3, "executionTimeMillisEstimate": 10, "docsExamined": 3,
                "inputStage": { "stage": "IXSCAN", "nReturned": 3, "executionTimeMillisEstimate": 4_i64 } } },
        );
        let plan = tree(&measured).unwrap();
        assert!(plan.analyzed && plan.step_times);
        assert_eq!(plan.execution_ms, Some(12.));
        let rows = plan.rows(&Default::default());
        assert!((rows[0].share - 0.6).abs() < 1e-9 && (rows[1].share - 0.4).abs() < 1e-9);
        assert!(plan.text().contains("\"queryPlanner\""));
    }

    #[test]
    fn a_pipeline_reads_from_its_last_stage_down() {
        let reply = doc! { "stages": [
            { "$cursor": { "queryPlanner": { "namespace": "s.t",
                "winningPlan": { "queryPlan": { "stage": "COLLSCAN" }, "slotBasedPlan": {} } },
                "executionStats": { "executionTimeMillis": 2, "nReturned": 9, "executionStages": { "stage": "scan" } } },
              "nReturned": 9_i64, "executionTimeMillisEstimate": 1_i64 },
            { "$group": { "_id": "$a" }, "nReturned": 2_i64, "executionTimeMillisEstimate": 3_i64 },
        ] };
        let plan = tree(&reply).unwrap();
        assert_eq!((plan.root.id, plan.root.operation.as_str()), (0, "$group"));
        let scan = &plan.root.children[0];
        assert_eq!((scan.id, scan.title()), (1, "COLLSCAN on s.t".to_owned()));
        assert_eq!(scan.actual.unwrap().rows, 9.);
        assert!(tree(&doc! { "ok": 1 }).is_err());
    }
}
