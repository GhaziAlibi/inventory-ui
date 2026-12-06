//! inventory.md as pages. Every `## ` heading starts a section; a section whose first line under
//! the heading is `<!-- app: <id> -->` describes the application whose namespaces are
//! `<id>-<env>`. Everything else is a platform section. Raw HTML in the file is shown as text.

use std::collections::HashSet;
use std::sync::LazyLock;

use pulldown_cmark::{CowStr, Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd, html};
use regex::Regex;
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// URL slug, unique
    pub slug: String,
    /// Heading text without markdown, e.g. "Shop (STAGING and PRODUCTION)"
    pub title: String,
    /// "Shop"
    pub name: String,
    /// "STAGING and PRODUCTION" (the heading's parenthesis), if any
    pub qualifier: Option<String>,
    /// Application id from the `<!-- app: id -->` marker
    pub app_id: Option<String>,
    /// Markdown body, marker removed
    pub body: String,
    /// Rendered HTML of the body
    pub html: String,
    /// Unchecked `- [ ]` items in the body
    pub open_items: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inventory {
    pub title: String,
    /// Rendered HTML of the text before the first section
    pub intro_html: String,
    pub sections: Vec<Section>,
}

impl Inventory {
    pub fn section(&self, slug: &str) -> Option<&Section> {
        self.sections.iter().find(|s| s.slug == slug)
    }

    pub fn app_section(&self, app_id: &str) -> Option<&Section> {
        self.sections.iter().find(|s| s.app_id.as_deref() == Some(app_id))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    pub id: String,
    pub text: String,
    pub level: usize,
}

static APP_MARKER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^<!--\s*app:\s*([a-z0-9][a-z0-9-]*)\s*-->\s*$").unwrap());
static COMMENT_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^<!--.*-->\s*$").unwrap());
static PAREN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.*?)\s*\((.*)\)\s*$").unwrap());
static OPEN_ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\s*- \[ \] ").unwrap());
static SUB_HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(#{3,4}) (.+)$").unwrap());
static BARE_URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"https?://[^\s<>"'`]+"#).unwrap());

/// Heading markdown → plain text (backticks and emphasis removed)
fn plain_heading(heading: &str) -> String {
    heading.replace(['`', '*', '_'], "").trim().to_owned()
}

pub fn slugify(text: &str) -> String {
    let folded: String = text.to_lowercase().nfkd().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).collect();
    let mut slug = String::with_capacity(folded.len());
    let mut gap = false;
    for c in folded.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if gap && !slug.is_empty() {
                slug.push('-');
            }
            gap = false;
            slug.push(c);
        } else {
            gap = true;
        }
    }
    if slug.is_empty() { "section".into() } else { slug }
}

/// `###` and `####` headings of a section body, for its table of contents
pub fn headings_of(body: &str) -> Vec<Heading> {
    let mut out = Vec::new();
    let mut fenced = false;
    for line in body.split('\n') {
        if line.starts_with("```") {
            fenced = !fenced;
        }
        if fenced {
            continue;
        }
        if let Some(m) = SUB_HEADING.captures(line) {
            let text = plain_heading(&m[2]);
            out.push(Heading { id: slugify(&text), text, level: m[1].len() });
        }
    }
    out
}

pub fn parse(source: &str) -> Inventory {
    let source = source.replace("\r\n", "\n");
    let lines: Vec<&str> = source.split('\n').collect();
    let title_line = lines.iter().copied().find(|l| l.starts_with("# "));
    let title = title_line.map(|l| plain_heading(&l[2..])).unwrap_or_else(|| "Inventory".into());

    let starts: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.starts_with("## ")).map(|(i, _)| i).collect();
    let intro: Vec<&str> = lines[..starts.first().copied().unwrap_or(lines.len())].iter().copied().filter(|l| Some(*l) != title_line).collect();

    let mut used = HashSet::new();
    let mut sections = Vec::new();
    for (n, &start) in starts.iter().enumerate() {
        let end = starts.get(n + 1).copied().unwrap_or(lines.len());
        let title = plain_heading(&lines[start][3..]);
        let mut body_lines: Vec<&str> = lines[start + 1..end].to_vec();

        let mut app_id = None;
        if let Some(first) = body_lines.iter().position(|l| !l.trim().is_empty())
            && let Some(m) = APP_MARKER.captures(body_lines[first])
        {
            app_id = Some(m[1].to_owned());
            body_lines.remove(first);
        }
        // Any other marker-like comment never reaches the page
        body_lines.retain(|l| !COMMENT_LINE.is_match(l));
        let body = body_lines.join("\n").trim().to_owned();

        let (head, qualifier) = match PAREN.captures(&title) {
            Some(m) => (m[1].to_owned(), Some(m[2].to_owned())),
            None => (title.clone(), None),
        };
        let name = match head.split_once(':') {
            Some((before, _)) => before.trim().to_owned(),
            None => head.trim().to_owned(),
        };
        let name = if name.is_empty() { title.clone() } else { name };

        let base = app_id.clone().unwrap_or_else(|| slugify(&title));
        let mut slug = base.clone();
        let mut i = 2;
        while used.contains(&slug) {
            slug = format!("{base}-{i}");
            i += 1;
        }
        used.insert(slug.clone());

        sections.push(Section { slug, name, qualifier, app_id, html: render_markdown(&body), open_items: OPEN_ITEM.find_iter(&body).count(), body, title });
    }

    Inventory { title, intro_html: render_markdown(intro.join("\n").trim()), sections }
}

// ---------------------------------------------------------------- markdown

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// javascript:, vbscript:, file: and data: links are dropped (their text stays)
fn safe_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    !["javascript:", "vbscript:", "file:", "data:"].iter().any(|p| lower.starts_with(p))
}

fn is_external(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

fn external_link_open(url: &str, title: &str) -> String {
    let title = if title.is_empty() { String::new() } else { format!(" title=\"{}\"", escape(title)) };
    format!("<a href=\"{}\"{title} target=\"_blank\" rel=\"noopener noreferrer\">", escape(url))
}

/// Bare http(s) URLs in text become links; trailing punctuation stays outside
fn linkify<'a>(text: &str, out: &mut Vec<Event<'a>>) {
    let mut last = 0;
    for m in BARE_URL.find_iter(text) {
        let mut url = m.as_str();
        loop {
            let trimmed = url.trim_end_matches(['.', ',', ';', ':', '!', '?']);
            let trimmed =
                if trimmed.ends_with(')') && trimmed.matches(')').count() > trimmed.matches('(').count() { &trimmed[..trimmed.len() - 1] } else { trimmed };
            if trimmed.len() == url.len() {
                break;
            }
            url = trimmed;
        }
        if url.len() <= "https://".len() {
            continue;
        }
        if m.start() > last {
            out.push(Event::Text(CowStr::from(text[last..m.start()].to_owned())));
        }
        out.push(Event::Html(CowStr::from(external_link_open(url, ""))));
        out.push(Event::Text(CowStr::from(url.to_owned())));
        out.push(Event::Html(CowStr::Borrowed("</a>")));
        last = m.start() + url.len();
    }
    if last < text.len() {
        out.push(Event::Text(CowStr::from(text[last..].to_owned())));
    }
}

enum Wrap {
    /// Rendered by this module (external link)
    Custom,
    /// Rendered as pulldown-cmark does
    Default,
    /// Dropped (unsafe URL): only the content shows
    Dropped,
}

/// Markdown → HTML: tables (wrapped so they scroll on their own), task lists, strikethrough,
/// heading ids, external links in a new tab without referrer, raw HTML shown as text.
pub fn render_markdown(source: &str) -> String {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let events: Vec<Event> = Parser::new_ext(source, options).collect();
    let mut out: Vec<Event> = Vec::with_capacity(events.len());
    let mut links: Vec<Wrap> = Vec::new();
    let mut images: Vec<Wrap> = Vec::new();
    let mut in_code = false;

    for (i, event) in events.iter().enumerate() {
        match event {
            Event::Start(Tag::Table(align)) => {
                out.push(Event::Html(CowStr::Borrowed("<div class=\"table-wrap\">")));
                out.push(Event::Start(Tag::Table(align.clone())));
            }
            Event::End(TagEnd::Table) => {
                out.push(Event::End(TagEnd::Table));
                out.push(Event::Html(CowStr::Borrowed("</div>\n")));
            }
            Event::TaskListMarker(done) => {
                let (class, label) = if *done { ("task-done", "done") } else { ("task-open", "open") };
                out.push(Event::Html(CowStr::from(format!("<span class=\"task {class}\" aria-label=\"{label}\"></span>"))));
            }
            Event::Start(Tag::Heading { level, id: _, classes, attrs }) => {
                // Sub-headings get ids, so a page can link to them
                let id = if *level == HeadingLevel::H1 {
                    None
                } else {
                    let mut text = String::new();
                    for e in &events[i + 1..] {
                        match e {
                            Event::End(TagEnd::Heading(_)) => break,
                            Event::Text(t) | Event::Code(t) => text.push_str(t),
                            _ => {}
                        }
                    }
                    Some(CowStr::from(slugify(&plain_heading(&text))))
                };
                out.push(Event::Start(Tag::Heading { level: *level, id, classes: classes.clone(), attrs: attrs.clone() }));
            }
            Event::Start(Tag::Link { link_type, dest_url, title, id }) => {
                if !safe_url(dest_url) {
                    links.push(Wrap::Dropped);
                } else if is_external(dest_url) && *link_type != LinkType::Email {
                    links.push(Wrap::Custom);
                    out.push(Event::Html(CowStr::from(external_link_open(dest_url, title))));
                } else {
                    links.push(Wrap::Default);
                    out.push(Event::Start(Tag::Link { link_type: *link_type, dest_url: dest_url.clone(), title: title.clone(), id: id.clone() }));
                }
            }
            Event::End(TagEnd::Link) => match links.pop() {
                Some(Wrap::Custom) => out.push(Event::Html(CowStr::Borrowed("</a>"))),
                Some(Wrap::Default) | None => out.push(Event::End(TagEnd::Link)),
                Some(Wrap::Dropped) => {}
            },
            Event::Start(Tag::Image { dest_url, .. }) => {
                if safe_url(dest_url) {
                    images.push(Wrap::Default);
                    out.push(event.clone());
                } else {
                    images.push(Wrap::Dropped);
                }
            }
            Event::End(TagEnd::Image) => {
                if let Some(Wrap::Default) | None = images.pop() {
                    out.push(event.clone());
                }
            }
            // Raw HTML is never passed through: it shows as text
            Event::Start(Tag::HtmlBlock) => out.push(Event::Start(Tag::Paragraph)),
            Event::End(TagEnd::HtmlBlock) => out.push(Event::End(TagEnd::Paragraph)),
            Event::Html(text) | Event::InlineHtml(text) => out.push(Event::Text(text.clone())),
            Event::Start(Tag::CodeBlock(_)) => {
                in_code = true;
                out.push(event.clone());
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code = false;
                out.push(event.clone());
            }
            Event::Text(text) if !in_code && links.is_empty() && images.is_empty() => linkify(text, &mut out),
            _ => out.push(event.clone()),
        }
    }

    let mut html_out = String::with_capacity(source.len() * 2);
    html::push_html(&mut html_out, out.into_iter());
    html_out
}
