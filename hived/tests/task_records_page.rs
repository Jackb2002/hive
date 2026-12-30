//! The dashboard's records assets (T49): served, linked from the page, and never writing stored
//! text as HTML.

#[test]
fn the_records_script_never_writes_html() {
    let js = include_str!("../assets/records.js");
    for sink in [
        "innerHTML",
        "outerHTML",
        "insertAdjacentHTML",
        "document.write",
        "eval(",
    ] {
        assert!(!js.contains(sink), "records.js uses {sink}");
    }
    let page = include_str!("../assets/index.html");
    let records = page.find("/assets/records.js").expect("page loads it");
    assert!(records < page.find("/assets/dashboard.js").unwrap());
    assert!(page.contains("/assets/records.css"));
}
