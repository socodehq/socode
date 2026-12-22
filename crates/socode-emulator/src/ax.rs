//! Accessibility trees in the shared node shape (D8): frames normalized to
//! 0..1 from the top-left of the screen, like touches.
//!
//! Follows the rules of Orca's `serve-sim-ax-normalization.ts` (rules only,
//! no code copied) with SOCode's decisions from task.md ("Accessibility"):
//! frames `((x − sx) / sw, (y − sy) / sh, w / sw, h / sh)` rounded to 4
//! decimals; the nested shape kept; a depth-first budget of at most
//! [`MAX_NODES`] nodes, roots included, with `truncated` on every node
//! whose children were cut; empty labels and values, and `enabled` when
//! true, left out of the JSON; nodes wholly outside 0..1 dropped with their
//! subtree; the whole wrapped as `{screen, node_count, truncated, nodes}`.
//!
//! The iOS helper sends its walk as [`RawAxNode`]s in points (the screen is
//! the first root's frame); Android's `uiautomator` reader sends its dump
//! in pixels (`android/uiautomator.rs`).

use crate::contract::{AxNode, NormFrame};
use serde::{Deserialize, Serialize};

/// The node budget of one tree (D8).
pub const MAX_NODES: usize = 500;

/// A rectangle in the source's own units (iOS points, Android pixels).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn is_usable(&self) -> bool {
        [self.x, self.y, self.width, self.height]
            .iter()
            .all(|v| v.is_finite())
            && self.width > 0.0
            && self.height > 0.0
    }
}

/// One element as a platform reads it, before normalization.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RawAxNode {
    /// The platform role: `AXButton` (the `AX` prefix is dropped), or a
    /// class name.
    #[serde(default)]
    pub role: String,
    /// The readable role ("button"), used when `role` is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clickable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focused: Option<bool>,
    pub frame: Rect,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<RawAxNode>,
}

/// The screen's size in the source's units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AxScreen {
    pub width: f64,
    pub height: f64,
}

/// A normalized tree: `{screen, node_count, truncated, nodes}`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AxTree {
    pub screen: AxScreen,
    pub node_count: usize,
    /// The budget cut something (a node's children or later roots).
    pub truncated: bool,
    pub nodes: Vec<AxNode>,
}

fn round4(value: f64) -> f64 {
    let rounded = (value * 10_000.0).round() / 10_000.0;
    // No "-0" in the JSON.
    if rounded == 0.0 {
        0.0
    } else {
        rounded
    }
}

/// `AXButton` → `Button`; an empty role falls back to the description,
/// then to "Element".
pub fn role_name(role: &str, description: Option<&str>) -> String {
    let role = role.trim();
    let stripped = role
        .strip_prefix("AX")
        .filter(|rest| !rest.is_empty())
        .unwrap_or(role);
    if !stripped.is_empty() {
        return stripped.to_string();
    }
    match description.map(str::trim).filter(|d| !d.is_empty()) {
        Some(description) => description.to_string(),
        None => "Element".to_string(),
    }
}

fn text(value: &Option<String>) -> String {
    value.as_deref().map(str::trim).unwrap_or("").to_string()
}

/// `frame` relative to `screen`, or `None` when it lies wholly outside
/// 0..1 (or is not a number).
pub fn normalize_frame(frame: &Rect, screen: &Rect) -> Option<NormFrame> {
    if !screen.is_usable() {
        return None;
    }
    let values = [frame.x, frame.y, frame.width, frame.height];
    if !values.iter().all(|v| v.is_finite()) {
        return None;
    }
    let normalized = NormFrame {
        x: round4((frame.x - screen.x) / screen.width),
        y: round4((frame.y - screen.y) / screen.height),
        width: round4(frame.width.max(0.0) / screen.width),
        height: round4(frame.height.max(0.0) / screen.height),
    };
    let outside = normalized.x >= 1.0
        || normalized.y >= 1.0
        || normalized.x + normalized.width <= 0.0
        || normalized.y + normalized.height <= 0.0;
    (!outside).then_some(normalized)
}

struct Walk<'a> {
    screen: &'a Rect,
    left: usize,
    count: usize,
    truncated: bool,
}

impl Walk<'_> {
    /// `raw` and its subtree, or `None` when it is off screen. Spends one
    /// unit of the budget per node kept.
    fn node(&mut self, raw: &RawAxNode) -> Option<AxNode> {
        let frame = normalize_frame(&raw.frame, self.screen)?;
        self.left -= 1;
        self.count += 1;
        let mut node = AxNode {
            role: role_name(&raw.role, raw.role_description.as_deref()),
            label: text(&raw.label),
            value: text(&raw.value),
            id: raw
                .id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_string),
            enabled: raw.enabled.unwrap_or(true),
            clickable: raw.clickable,
            focused: raw.focused,
            frame,
            children: Vec::new(),
            truncated: false,
        };
        for child in &raw.children {
            if self.left == 0 {
                node.truncated = true;
                self.truncated = true;
                break;
            }
            if let Some(child) = self.node(child) {
                node.children.push(child);
            }
        }
        Some(node)
    }
}

/// Normalizes `roots` against `screen` (else the first root's frame) with
/// at most `max_nodes` nodes (clamped to 1..=[`MAX_NODES`]).
pub fn normalize(roots: &[RawAxNode], screen: Option<Rect>, max_nodes: usize) -> AxTree {
    let Some(screen) = screen
        .filter(Rect::is_usable)
        .or_else(|| roots.first().map(|r| r.frame).filter(Rect::is_usable))
    else {
        return AxTree::default();
    };
    let mut walk = Walk {
        screen: &screen,
        left: max_nodes.clamp(1, MAX_NODES),
        count: 0,
        truncated: false,
    };
    let mut nodes = Vec::new();
    for root in roots {
        if walk.left == 0 {
            walk.truncated = true;
            break;
        }
        if let Some(node) = walk.node(root) {
            nodes.push(node);
        }
    }
    AxTree {
        screen: AxScreen {
            width: screen.width,
            height: screen.height,
        },
        node_count: walk.count,
        truncated: walk.truncated,
        nodes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn raw(role: &str, label: &str, frame: (f64, f64, f64, f64)) -> RawAxNode {
        RawAxNode {
            role: role.into(),
            label: (!label.is_empty()).then(|| label.to_string()),
            frame: Rect {
                x: frame.0,
                y: frame.1,
                width: frame.2,
                height: frame.3,
            },
            ..RawAxNode::default()
        }
    }

    fn app() -> RawAxNode {
        let mut root = raw("AXApplication", "Settings", (0.0, 0.0, 402.0, 874.0));
        let mut list = raw("AXGroup", "", (0.0, 100.0, 402.0, 700.0));
        list.children = vec![
            raw("AXButton", "General", (16.0, 120.0, 370.0, 44.0)),
            raw("AXButton", "Off screen", (16.0, 900.0, 370.0, 44.0)),
            raw("AXStaticText", "Half", (-100.0, 300.0, 150.0, 20.0)),
        ];
        root.children = vec![list];
        root
    }

    #[test]
    fn frames_are_relative_to_the_first_root_and_rounded() {
        let tree = normalize(&[app()], None, MAX_NODES);
        assert_eq!(
            tree.screen,
            AxScreen {
                width: 402.0,
                height: 874.0
            }
        );
        assert_eq!(tree.node_count, 4, "the off-screen button is dropped");
        assert!(!tree.truncated);
        let general = &tree.nodes[0].children[0].children[0];
        assert_eq!(general.role, "Button");
        assert_eq!(general.label, "General");
        assert_eq!(
            general.frame,
            NormFrame {
                x: 0.0398,
                y: 0.1373,
                width: 0.9204,
                height: 0.0503
            }
        );
        let half = &tree.nodes[0].children[0].children[1];
        assert_eq!(half.frame.x, -0.2488, "partly visible nodes stay");
    }

    #[test]
    fn a_screen_offset_moves_the_origin() {
        let screen = Rect {
            x: 100.0,
            y: 50.0,
            width: 200.0,
            height: 100.0,
        };
        let node = raw("AXButton", "B", (150.0, 75.0, 50.0, 25.0));
        let tree = normalize(&[node], Some(screen), 10);
        assert_eq!(
            tree.nodes[0].frame,
            NormFrame {
                x: 0.25,
                y: 0.25,
                width: 0.25,
                height: 0.25
            }
        );
    }

    #[test]
    fn the_budget_cuts_depth_first_and_marks_the_parent() {
        let tree = normalize(&[app()], None, 3);
        assert_eq!(tree.node_count, 3);
        assert!(tree.truncated);
        let list = &tree.nodes[0].children[0];
        assert_eq!(list.children.len(), 1);
        assert!(list.truncated);
        assert!(!tree.nodes[0].truncated);
        // A budget of one keeps only the first root.
        let tree = normalize(&[app(), app()], None, 1);
        assert_eq!(tree.node_count, 1);
        assert!(tree.truncated);
        assert_eq!(tree.nodes.len(), 1);
        assert!(tree.nodes[0].truncated);
        // Budgets are clamped.
        assert_eq!(normalize(&[app()], None, 0).node_count, 1);
        assert_eq!(normalize(&[app()], None, 100_000).node_count, 4);
    }

    #[test]
    fn roles_ids_and_empty_fields() {
        assert_eq!(role_name("AXStaticText", None), "StaticText");
        assert_eq!(role_name("AX", Some("x")), "AX");
        assert_eq!(role_name("", Some(" heading ")), "heading");
        assert_eq!(role_name("", None), "Element");
        assert_eq!(role_name("TextView", None), "TextView");
        let mut node = raw("AXTextField", "", (0.0, 0.0, 10.0, 10.0));
        node.value = Some("  ".into());
        node.id = Some(" ".into());
        node.enabled = Some(false);
        node.focused = Some(true);
        let tree = normalize(&[node], None, 5);
        let json = serde_json::to_value(&tree).unwrap();
        assert_eq!(
            json,
            json!({
                "screen": {"width": 10.0, "height": 10.0},
                "node_count": 1,
                "truncated": false,
                "nodes": [{
                    "role": "TextField",
                    "enabled": false,
                    "focused": true,
                    "frame": {"x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0}
                }]
            })
        );
    }

    #[test]
    fn unusable_screens_give_an_empty_tree() {
        assert_eq!(normalize(&[], None, 10), AxTree::default());
        let flat = raw("AXApplication", "", (0.0, 0.0, 0.0, 874.0));
        assert_eq!(normalize(&[flat], None, 10).node_count, 0);
        let nan = raw("AXButton", "", (f64::NAN, 0.0, 1.0, 1.0));
        let screen = Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        };
        assert_eq!(normalize(&[nan], Some(screen), 10).node_count, 0);
    }

    #[test]
    fn raw_nodes_read_the_helper_json() {
        let raw: RawAxNode = serde_json::from_value(json!({
            "role": "AXButton",
            "role_description": "button",
            "label": "General",
            "id": "com.apple.settings.general",
            "frame": {"x": 1.0, "y": 2.0, "width": 3.0, "height": 4.0},
            "children": [{"role": "AXImage", "frame": {"x": 1.0, "y": 2.0, "width": 1.0, "height": 1.0}}]
        }))
        .unwrap();
        assert_eq!(raw.children.len(), 1);
        assert_eq!(raw.enabled, None);
        let tree = normalize(&[raw], None, 10);
        assert_eq!(
            tree.nodes[0].id.as_deref(),
            Some("com.apple.settings.general")
        );
        assert_eq!(tree.nodes[0].children[0].role, "Image");
    }
}
