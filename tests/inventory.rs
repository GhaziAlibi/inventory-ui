mod common;

use inventory_ui::inventory::{Heading, headings_of, parse, slugify};
use regex::Regex;

#[test]
fn splits_the_file_into_its_sections_in_order() {
    let inv = common::load_inventory();
    assert_eq!(inv.title, "Inventory");
    let slugs: Vec<&str> = inv.sections.iter().map(|s| s.slug.as_str()).collect();
    assert_eq!(slugs, ["servers", "cloudflare-zone-example-com", "github", "shop", "blog", "market", "keeper", "inventory", "open-items"]);
}

#[test]
fn reads_the_application_markers_and_removes_them_from_the_page() {
    let inv = common::load_inventory();
    let apps: Vec<(&str, &str, &str)> =
        inv.sections.iter().filter_map(|s| Some((s.app_id.as_deref()?, s.name.as_str(), s.qualifier.as_deref().unwrap_or("")))).collect();
    assert_eq!(
        apps,
        [
            ("shop", "Shop", "STAGING and PRODUCTION"),
            ("blog", "Blog", "third-party, PRODUCTION only"),
            ("market", "Market", "STAGING only"),
            ("keeper", "Keeper", "STAGING only"),
            ("inventory", "Inventory UI", "PRODUCTION"),
        ]
    );
    // Marker lines are gone; a marker quoted in `code` stays, escaped
    let marker_line = Regex::new(r"(?m)^<!--.*-->\s*$").unwrap();
    for s in &inv.sections {
        assert!(!marker_line.is_match(&s.body), "{}", s.slug);
        assert!(!s.html.contains("<!--"), "{}", s.slug);
    }
}

#[test]
fn keeps_every_table_and_wraps_it_so_it_scrolls_on_its_own() {
    let inv = common::load_inventory();
    let source: String = inv.sections.iter().map(|s| s.body.as_str()).collect::<Vec<_>>().join("\n");
    let tables = Regex::new(r"(?m)^\|---").unwrap().find_iter(&source).count();
    let html: String = inv.sections.iter().map(|s| s.html.as_str()).collect();
    assert!(tables >= 5);
    assert_eq!(html.matches("<div class=\"table-wrap\"><table>").count(), tables);
}

#[test]
fn counts_the_open_items() {
    let inv = common::load_inventory();
    let open = inv.section("open-items").unwrap();
    assert_eq!(open.open_items, 2);
}

#[test]
fn never_lets_markup_from_the_file_through() {
    let doc = parse("# T\n\n## A\n\n<script>alert(1)</script>\n\n[x](javascript:alert(1)) <img src=x onerror=alert(1)> ![p](data:image/png;base64,AAAA)\n");
    let html = &doc.sections[0].html;
    let lower = html.to_lowercase();
    assert!(!lower.contains("<script") && !lower.contains("<img") && !lower.contains("href=\"javascript:"), "{html}");
    assert!(html.contains("&lt;script&gt;"), "{html}");
}

#[test]
fn renders_task_lists_heading_anchors_and_safe_external_links() {
    let doc = parse("# T\n\n## A\n\n### `prod` box\n\n- [ ] open one\n- [x] done one\n\n[site](https://example.com) and https://example.org/x.\n");
    let s = &doc.sections[0];
    assert!(s.html.contains("<h3 id=\"prod-box\">"), "{}", s.html);
    assert!(Regex::new(r#"class="task task-open"[^>]*></span>open one"#).unwrap().is_match(&s.html), "{}", s.html);
    assert!(Regex::new(r#"class="task task-done"[^>]*></span>done one"#).unwrap().is_match(&s.html), "{}", s.html);
    assert!(s.html.contains("<a href=\"https://example.com\" target=\"_blank\" rel=\"noopener noreferrer\">site</a>"), "{}", s.html);
    // A bare URL becomes a link; the full stop after it does not
    assert!(s.html.contains("<a href=\"https://example.org/x\" target=\"_blank\" rel=\"noopener noreferrer\">https://example.org/x</a>."), "{}", s.html);
    assert_eq!(s.open_items, 1);
    assert_eq!(headings_of(&s.body), [Heading { id: "prod-box".into(), text: "prod box".into(), level: 3 }]);
}

#[test]
fn gives_duplicate_headings_distinct_slugs() {
    let doc = parse("# T\n\n## Same\n\na\n\n## Same\n\nb\n");
    let slugs: Vec<&str> = doc.sections.iter().map(|s| s.slug.as_str()).collect();
    assert_eq!(slugs, ["same", "same-2"]);
    assert_eq!(slugify("Cloudflare: zone `keeper.example.com`"), "cloudflare-zone-keeper-example-com");
    assert_eq!(slugify("Café déjà vu"), "cafe-deja-vu");
    assert_eq!(slugify("!!!"), "section");
}
