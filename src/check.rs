//! `inventory-ui check [path]`: checks an inventory.md the way the server reads it, for the CI of
//! the repository that holds it. Fails on what would make a page wrong: no sections, an
//! application id used twice, or an app marker that is not the first line of its section (it
//! would be ignored). Lists the sections.

use std::collections::HashMap;

use crate::inventory;

pub struct Report {
    /// One line per section
    pub listing: String,
    pub problems: Vec<String>,
    pub sections: usize,
    pub applications: usize,
}

pub fn check(source: &str) -> Report {
    let inv = inventory::parse(source);
    let mut problems = Vec::new();
    if inv.sections.is_empty() {
        problems.push("no \"## \" sections".to_owned());
    }

    let mut seen: HashMap<&str, &str> = HashMap::new();
    for s in &inv.sections {
        let Some(id) = s.app_id.as_deref() else { continue };
        if let Some(other) = seen.get(id) {
            problems.push(format!("application \"{id}\" is marked on both \"{other}\" and \"{}\"", s.title));
        }
        seen.insert(id, &s.title);
    }

    // A marker anywhere but right under its heading is dropped by the parser: say so
    let lines: Vec<&str> = source.split('\n').collect();
    for (i, line) in lines.iter().enumerate() {
        if !line.starts_with("<!--") || !line[4..].trim_start().starts_with("app:") {
            continue;
        }
        let prev = lines[..i].iter().rev().find(|l| !l.trim().is_empty());
        if !prev.is_some_and(|p| p.starts_with("## ")) {
            problems.push(format!("line {}: an app marker must be the first line under a \"## \" heading", i + 1));
        }
    }

    let mut listing = String::new();
    for s in &inv.sections {
        let kind = match &s.app_id {
            Some(id) => format!("app {id:<16}"),
            None => format!("{:<20}", "doc"),
        };
        let open = if s.open_items > 0 { format!("  ({} open)", s.open_items) } else { String::new() };
        listing.push_str(&format!("{kind} {}{open}\n", s.title));
    }
    Report { listing, problems, sections: inv.sections.len(), applications: seen.len() }
}

/// Prints the report; the exit code is 1 when there is a problem
pub fn run(path: &str) -> i32 {
    let source = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{path}: {e}");
            return 1;
        }
    };
    let report = check(&source);
    print!("{}", report.listing);
    if !report.problems.is_empty() {
        eprintln!("\n{path}:\n- {}", report.problems.join("\n- "));
        return 1;
    }
    println!("\n{path}: {} sections, {} applications", report.sections, report.applications);
    0
}
