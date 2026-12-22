//! `uiautomator dump` XML to the shared accessibility node shape (D8).
//!
//! One shell call dumps into a private file under `/data/local/tmp` (not
//! `/sdcard`, unmounted early in boot or under scoped storage), prints it and
//! removes it. The dump's own messages stay in the output: "ERROR: could not
//! get idle state." (a screen that keeps changing, such as a ticking clock,
//! after uiautomator's 10 s wait) answers `emulator_not_ready`. Bounds `[l,t][r,b]` are in the current (rotated)
//! screen's pixels; `wm size` is the natural size, swapped when the
//! hierarchy's `rotation` is odd. The nodes are normalized by the shared
//! [`crate::ax::normalize`] (0..1 frames rounded to 4 decimals, off-screen
//! nodes dropped, a depth-first budget, `truncated`). Note: a dump kills a running UiAutomation (Espresso, Appium).

use crate::ax::{RawAxNode, Rect};
use crate::contract::AxNode;
use crate::error::{EmulatorError, ErrorCode};

/// The shell line that dumps, prints and removes the hierarchy.
pub fn dump_command(token: &str) -> String {
    let path = format!("/data/local/tmp/socode-ui-{token}.xml");
    format!("uiautomator dump {path}; cat {path} 2>/dev/null; rm -f {path}")
}

/// Whether the dump output is uiautomator's error text rather than XML.
pub fn dump_error(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| {
            line.get(..6)
                .is_some_and(|head| head.eq_ignore_ascii_case("error:"))
        })
        .map(str::to_string)
}

/// `[l,t][r,b]`; negative values are allowed.
pub fn parse_bounds(bounds: &str) -> Option<(i64, i64, i64, i64)> {
    let mut numbers = bounds
        .split(['[', ']', ','])
        .filter(|part| !part.trim().is_empty())
        .map(|part| part.trim().parse::<i64>());
    let l = numbers.next()?.ok()?;
    let t = numbers.next()?.ok()?;
    let r = numbers.next()?.ok()?;
    let b = numbers.next()?.ok()?;
    if numbers.next().is_some() {
        return None;
    }
    Some((l, t, r, b))
}

/// The short class name: `android.widget.TextView` → `TextView`.
pub fn short_class(class: &str) -> &str {
    class.rsplit(['.', '$']).next().unwrap_or(class)
}

/// `node` and its subtree as raw nodes in pixels; [`crate::ax::normalize`]
/// turns them into the shared shape. A node without readable bounds gets a
/// frame that is not a number, which normalization drops with its subtree.
fn raw_node(node: roxmltree::Node) -> RawAxNode {
    let attr = |name: &str| node.attribute(name).unwrap_or("").to_string();
    let flag = |name: &str| node.attribute(name).map(|v| v == "true");
    let frame = node.attribute("bounds").and_then(parse_bounds).map_or(
        Rect {
            x: f64::NAN,
            y: f64::NAN,
            width: f64::NAN,
            height: f64::NAN,
        },
        |(l, t, r, b)| Rect {
            x: l as f64,
            y: t as f64,
            width: (r - l).max(0) as f64,
            height: (b - t).max(0) as f64,
        },
    );
    let text = attr("text");
    let desc = attr("content-desc");
    let hint = attr("hint");
    let class = attr("class");
    let label = if !desc.is_empty() {
        desc
    } else if !text.is_empty() {
        text.clone()
    } else {
        hint
    };
    let password = flag("password") == Some(true);
    RawAxNode {
        role: if class.is_empty() {
            "View".to_string()
        } else {
            short_class(&class).to_string()
        },
        role_description: None,
        label: Some(label),
        value: (!password).then_some(text),
        id: Some(attr("resource-id")),
        enabled: flag("enabled"),
        clickable: flag("clickable").filter(|c| *c),
        focused: flag("focused").filter(|f| *f),
        frame,
        children: node
            .children()
            .filter(|c| c.has_tag_name("node"))
            .map(raw_node)
            .collect(),
    }
}

/// The parsed tree.
#[derive(Clone, Debug, PartialEq)]
pub struct AxTree {
    pub nodes: Vec<AxNode>,
    pub node_count: usize,
    pub truncated: bool,
    /// The screen the frames are relative to, in pixels (after rotation).
    pub screen: (u32, u32),
}

/// Parses a dump. `natural` is `wm size` (portrait for phones); it is swapped
/// when the hierarchy reports an odd rotation.
pub fn parse_dump(
    xml: &str,
    natural: (u32, u32),
    max_nodes: usize,
) -> Result<AxTree, EmulatorError> {
    if let Some(error) = dump_error(xml) {
        return Err(EmulatorError::new(
            ErrorCode::NotReady,
            format!("uiautomator could not read the screen ({error}); retry shortly."),
        ));
    }
    let start = xml
        .find("<?xml")
        .or_else(|| xml.find("<hierarchy"))
        .ok_or_else(|| {
            EmulatorError::new(
                ErrorCode::CommandFailed,
                format!(
                    "uiautomator dump printed no hierarchy: {}",
                    super::command::tail_chars(xml.trim(), 512)
                ),
            )
        })?;
    let end = xml.rfind("</hierarchy>").map(|i| i + "</hierarchy>".len());
    let body = &xml[start..end.unwrap_or(xml.len())];
    let doc = roxmltree::Document::parse(body).map_err(|err| {
        EmulatorError::new(
            ErrorCode::CommandFailed,
            format!("uiautomator dump is not valid XML: {err}."),
        )
    })?;
    let root = doc.root_element();
    let rotation: u32 = root
        .attribute("rotation")
        .and_then(|r| r.parse().ok())
        .unwrap_or(0);
    let (w, h) = if rotation % 2 == 1 {
        (natural.1, natural.0)
    } else {
        natural
    };
    if w == 0 || h == 0 {
        return Err(EmulatorError::new(
            ErrorCode::NotReady,
            "The display size is not known yet; retry shortly.",
        ));
    }
    let roots: Vec<RawAxNode> = root
        .children()
        .filter(|c| c.has_tag_name("node"))
        .map(raw_node)
        .collect();
    let screen = Rect {
        x: 0.0,
        y: 0.0,
        width: f64::from(w),
        height: f64::from(h),
    };
    let tree = crate::ax::normalize(&roots, Some(screen), max_nodes);
    Ok(AxTree {
        nodes: tree.nodes,
        node_count: tree.node_count,
        truncated: tree.truncated,
        screen: (w, h),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::NormFrame;

    const DUMP: &str = r#"UI hierchary dumped to: /dev/tty
<?xml version='1.0' encoding='UTF-8' standalone='yes' ?><hierarchy rotation="0"><node index="0" text="" resource-id="" class="android.widget.FrameLayout" package="com.android.settings" content-desc="" checkable="false" checked="false" clickable="false" enabled="true" focusable="false" focused="false" scrollable="false" long-clickable="false" password="false" selected="false" bounds="[0,0][1080,2400]"><node index="0" text="Network &amp; internet" resource-id="android:id/title" class="android.widget.TextView" package="com.android.settings" content-desc="" checkable="false" checked="false" clickable="true" enabled="true" focusable="true" focused="false" scrollable="false" long-clickable="false" password="false" selected="false" bounds="[54,600][1026,700]" /><node index="1" text="" resource-id="" class="android.widget.ImageButton" package="com.android.settings" content-desc="Search settings" checkable="false" checked="false" clickable="true" enabled="false" focusable="true" focused="true" scrollable="false" long-clickable="false" password="false" selected="false" bounds="[-20,100][108,228]" /><node index="2" text="secret" resource-id="pw" class="android.widget.EditText" password="true" bounds="[0,300][540,400]" /><node index="3" text="off" class="android.view.View" bounds="[1080,0][1200,100]" /></node></hierarchy>"#;

    #[test]
    fn dump_becomes_normalized_nodes() {
        let tree = parse_dump(DUMP, (1080, 2400), 500).unwrap();
        assert_eq!(tree.screen, (1080, 2400));
        assert_eq!(tree.node_count, 4);
        assert!(!tree.truncated);
        let root = &tree.nodes[0];
        assert_eq!(root.role, "FrameLayout");
        assert_eq!(
            root.frame,
            NormFrame {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0
            }
        );
        assert_eq!(root.children.len(), 3, "the off-screen node is dropped");
        let title = &root.children[0];
        assert_eq!(title.role, "TextView");
        assert_eq!(title.label, "Network & internet");
        assert_eq!(title.value, "Network & internet");
        assert_eq!(title.id.as_deref(), Some("android:id/title"));
        assert_eq!(title.clickable, Some(true));
        assert_eq!(title.focused, None);
        assert_eq!(title.frame.x, 0.05);
        assert_eq!(title.frame.y, 0.25);
        assert_eq!(title.frame.width, 0.9);
        assert_eq!(title.frame.height, 0.0417);
        let search = &root.children[1];
        assert_eq!(search.label, "Search settings");
        assert_eq!(search.value, "");
        assert!(!search.enabled);
        assert_eq!(search.focused, Some(true));
        assert_eq!(search.frame.x, -0.0185);
        let password = &root.children[2];
        assert_eq!(password.label, "secret");
        assert_eq!(password.value, "", "password text is not a value");
        let json = serde_json::to_value(title).unwrap();
        assert_eq!(json["role"], "TextView");
        assert!(json.get("enabled").is_none());
    }

    #[test]
    fn budget_cuts_depth_first() {
        let tree = parse_dump(DUMP, (1080, 2400), 2).unwrap();
        assert_eq!(tree.node_count, 2);
        assert!(tree.truncated);
        assert!(tree.nodes[0].truncated);
        assert_eq!(tree.nodes[0].children.len(), 1);
    }

    #[test]
    fn rotation_swaps_the_natural_size() {
        let xml = r#"<?xml version='1.0' ?><hierarchy rotation="1"><node class="a.B" bounds="[0,0][2400,1080]"><node class="a.C" bounds="[1200,540][2400,1080]"/></node></hierarchy>"#;
        let tree = parse_dump(xml, (1080, 2400), 500).unwrap();
        assert_eq!(tree.screen, (2400, 1080));
        let child = &tree.nodes[0].children[0];
        assert_eq!((child.frame.x, child.frame.y), (0.5, 0.5));
        assert_eq!((child.frame.width, child.frame.height), (0.5, 0.5));
    }

    #[test]
    fn errors_and_bounds() {
        let err = parse_dump("ERROR: could not get idle state.\n", (1, 1), 10).unwrap_err();
        assert_eq!(err.code, ErrorCode::NotReady);
        assert_eq!(dump_error("şşşş\nok"), None);
        let err = parse_dump("Killed\n", (1, 1), 10).unwrap_err();
        assert_eq!(err.code, ErrorCode::CommandFailed);
        assert_eq!(parse_bounds("[0,-5][10,20]"), Some((0, -5, 10, 20)));
        assert_eq!(parse_bounds("[0,0][10]"), None);
        assert_eq!(parse_bounds("[a,0][1,2]"), None);
        assert_eq!(short_class("android.widget.TextView"), "TextView");
        assert_eq!(short_class("com.x.Outer$Inner"), "Inner");
        assert_eq!(short_class("View"), "View");
        assert!(dump_command("ab12").contains("/data/local/tmp/socode-ui-ab12.xml"));
    }
}
