use super::*;

const PAGE: &str = "https://claude.ai/artifact/abc-123";

fn call(name: &str, input: &str, output: &str, state: ToolState) -> ToolCall {
    let mut call = ToolCall::new("call", name);
    call.input = input.into();
    call.output = output.into();
    call.state = state;
    call
}

#[test]
fn only_a_finished_publish_call_is_an_artifact() {
    use ToolState::{Completed, Running};
    let input = r#"{"file_path": "/work/trip-plan.html"}"#;
    let output = format!("Published /work/trip-plan.html at {PAGE} (Version 1, private)");
    let artifact = |description: Option<&str>| {
        Some(Published {
            url: PAGE.into(),
            path: "/work/trip-plan.html".into(),
            description: description.map(str::to_owned),
        })
    };
    assert_eq!(
        published(&call("Artifact", input, &output, Completed)),
        artifact(None)
    );
    let described = r#"{"file_path": "/work/trip-plan.html", "description": "A week away"}"#;
    assert_eq!(
        published(&call("Artifact", described, &output, Completed)),
        artifact(Some("A week away"))
    );
    for end in ["", "\nShare it from the page.", "(Version 2)"] {
        let output = format!("Published /work/trip-plan.html at {PAGE}{end}");
        let found = published(&call("Artifact", input, &output, Completed));
        assert_eq!(found.unwrap().url, PAGE, "{end:?}");
    }

    let elsewhere = "Published /work/trip-plan.html at https://example.com/artifact/abc-123";
    let other_page = "Published /work/trip-plan.html at https://claude.ai/settings";
    let help = format!("See {PAGE} for an example.");
    for (name, input, output, state) in [
        (
            "Artifact",
            r#"{"action": "quickstart"}"#,
            &*output,
            Completed,
        ),
        ("Artifact", r#"{"action": "read"}"#, &*output, Completed),
        ("Artifact", input, &*output, Running),
        ("Artifact", input, &*help, Completed),
        ("Artifact", input, elsewhere, Completed),
        ("Artifact", input, other_page, Completed),
        ("Write", input, &*output, Completed),
    ] {
        let call = call(name, input, output, state);
        assert_eq!(published(&call), None, "{name} {input} {output}");
    }
}

#[test]
fn an_address_is_the_same_whatever_follows_its_id() {
    for other in ["/", "?version=2", "#part", "/?a=b#c"] {
        assert!(same_address(PAGE, &format!("{PAGE}{other}")), "{other}");
    }
    assert!(!same_address(PAGE, "https://claude.ai/artifact/abc-1234"));
}

#[test]
fn the_title_is_the_pages_own_else_the_files_name() {
    let named = |page: &str| title("/work/trip-plan.html", Some(page));
    assert_eq!(
        named("<!doctype html><html><head><TITLE lang=en>\n A week\n &amp; more </Title>"),
        "A week & more"
    );
    let wide = "A&\u{20ac}\u{20ac}\u{20ac}\u{20ac}\u{20ac}";
    assert_eq!(named(&format!("<title>{wide}</title>")), wide);
    assert_eq!(
        named("<title>One</title><svg><title>Two</title></svg>"),
        "One"
    );
    for page in [
        "<p>No title</p>",
        "<title> </title>",
        "<title>Never closed",
        "<svg><title>A drawing's</title></svg>",
    ] {
        assert_eq!(named(page), "trip-plan", "{page}");
    }
    assert_eq!(title("/work/notes.md", None), "notes");
}

#[test]
fn a_fragment_gets_a_skeleton_and_no_origin() {
    let html = framed(r#"<p class="x">Tom &amp; Ada</p>"#, false);
    let (outer, page) = html.split_once(" srcdoc=\"").unwrap();
    let page = page.strip_suffix("\"></iframe>").unwrap();
    assert!(!page.contains('"'), "the page cannot end its frame");
    let page = page.replace("&quot;", "\"").replace("&amp;", "&");
    assert!(page.starts_with("<!doctype html><html data-theme=\"dark\"><head><meta charset="));
    assert!(page.contains("width=device-width") && page.contains("color-scheme:dark"));
    assert!(page.ends_with(r#"<body><p class="x">Tom &amp; Ada</p>"#));
    assert!(framed("", true).contains("color-scheme:light"));

    assert!(outer.contains("sandbox=\"allow-scripts allow-popups\""));
    assert!(!outer.contains("allow-same-origin"));
    // What is not named is refused: requests, frames, forms and images.
    let policy = page.split("content=\"").nth(1).unwrap();
    let policy = policy.split('"').next().unwrap();
    assert!(policy.starts_with("default-src 'none';"));
    assert!(!policy.contains("connect-src") && !policy.contains("frame-src"));
    assert!(policy.contains("img-src data: blob:;") && policy.contains("form-action 'none'"));
    assert!(!policy.contains("https: ") && !policy.contains("https:;") && !policy.contains('*'));
}
