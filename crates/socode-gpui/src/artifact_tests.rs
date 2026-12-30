use super::*;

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
