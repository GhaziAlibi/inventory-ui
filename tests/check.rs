mod common;

use std::process::Command;

use inventory_ui::check::check;

#[test]
fn accepts_the_example_inventory_and_lists_its_sections() {
    let source = std::fs::read_to_string(common::inventory_path()).unwrap();
    let r = check(&source);
    assert!(r.problems.is_empty(), "{:?}", r.problems);
    assert!(r.listing.contains("app shop             Shop (STAGING and PRODUCTION)\n"), "{}", r.listing);
    assert!(r.listing.contains("doc                  Open items  (2 open)\n"), "{}", r.listing);
    assert_eq!((r.sections, r.applications), (9, 5));
}

#[test]
fn refuses_an_application_marked_twice() {
    let r = check("# I\n\n## A\n<!-- app: x -->\n\n## B\n<!-- app: x -->\n");
    assert_eq!(r.problems, ["application \"x\" is marked on both \"A\" and \"B\""]);
}

#[test]
fn refuses_a_marker_that_is_not_right_under_its_heading() {
    let r = check("# I\n\n## A\n\ntext\n\n<!-- app: x -->\n");
    assert_eq!(r.problems, ["line 7: an app marker must be the first line under a \"## \" heading"]);
}

#[test]
fn refuses_a_file_without_sections() {
    assert_eq!(check("# I\n\nnothing\n").problems, ["no \"## \" sections"]);
}

#[test]
fn the_command_exits_1_on_a_problem_and_0_otherwise() {
    let bin = env!("CARGO_BIN_EXE_inventory-ui");
    let ok = Command::new(bin).args(["check", common::inventory_path().to_str().unwrap()]).output().unwrap();
    assert_eq!(ok.status.code(), Some(0), "{}", String::from_utf8_lossy(&ok.stderr));
    assert!(String::from_utf8_lossy(&ok.stdout).contains("9 sections, 5 applications"));

    let dir = std::env::temp_dir().join(format!("inventory-check-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bad = dir.join("inventory.md");
    std::fs::write(&bad, "# I\n\n## A\n<!-- app: x -->\n\n## B\n<!-- app: x -->\n").unwrap();
    let out = Command::new(bin).args(["check", bad.to_str().unwrap()]).output().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("marked on both"));

    let missing = Command::new(bin).args(["check", "/nonexistent/inventory.md"]).output().unwrap();
    assert_eq!(missing.status.code(), Some(1));
}
