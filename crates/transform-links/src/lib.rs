//! First-party plugin for links between documents, and the site's link
//! resolver.
//!
//! Six hooks, in stage `edit`. Two document hooks collect what the
//! site holds: `collect` records the anchors each document defines (ids of
//! sections, headings, figures, `anchor` and `object_target` nodes), the
//! documents and labels it links to, the names of its `std:label` targets
//! and its first heading (collection `links-pages`), and writes each
//! anchor and object target to the `link-targets` collection; `titles`
//! records each document's `title` metadata (collection `links-titles`),
//! and so which documents there are. The project hook `index` joins the
//! two once (collection `links-index`): each page's title and anchors, the
//! pages defining each anchor, and the pages linking to each page. Then,
//! for every document, `resolve`:
//!
//! - **Resolves references.** A `pending_reference` (domain, role, target)
//!   becomes a link to the `link-targets` entry it names (see
//!   [`LinkTargetEntry`]): its domain one the role searches (in order) and
//!   its kind one the role takes, as the `link-roles` collection says
//!   (see [`LinkRoleEntry`]; a role no entry declares takes the kind of
//!   its name, in its own domain; `std:any` takes anything), its name the
//!   target in an enclosing scope (innermost first) or the bare target.
//!   Local entries win over
//!   external ones (those with `target.url`; the `prefer` setting turns
//!   this round), then the lowest `priority`, then collection order. An
//!   anchor's id is a `std:label` entry, so `:ref:` reaches any anchor;
//!   `std:label` object targets are found by name too (compared
//!   lower-cased, spaces collapsed), before the ids of other anchors. One nothing names is left alone; the
//!   host reports what is left.
//!
//! and `apply`:
//!
//! - **Resolves labels.** A link whose `target` is a `label` gets the
//!   document defining that anchor (`broken-label` if none does,
//!   `ambiguous-label` if several do; the first in source order wins, a
//!   `std:label` target before other anchors).
//! - **Checks links and images.** A link to a file that does not exist under
//!   the source directory, and that no plugin adds to the output (see
//!   [`STATIC_FILES`]), is reported as a `broken-link` warning; an anchor
//!   the target document does not define is a `broken-anchor` warning.
//!   External URLs are not checked.
//! - **Fills in cross-references.** A link with no text, such as
//!   `[](guide.md#setup)`, gets the title of the heading it points to, or of
//!   the page if it has no fragment. An anchor without a title shows its
//!   id.
//!
//! and `backlinks` (if enabled) adds a `custom:backlinks` node at the end
//! of the document listing the pages that link to it, by path or by a
//! label it defines.
//!
//! Options:
//!
//! | Option | Default | Meaning |
//! |---|---|---|
//! | `check` | `true` | Report broken links and anchors. |
//! | `prefer` | `"local"` | Which link targets win a reference: `"local"` or `"external"` ones. |
//! | `backlinks` | `false` | Add the list of pages linking here. |
//! | `backlinks_title` | `"Pages linking here"` | Text shown above that list. |
//!
//! A link's `target`, set by the host or the parser, says where it points;
//! links without one (and images) are resolved from their URL, relative to
//! the linking document or, if they start with `/`, to the source
//! directory.

use std::collections::{BTreeMap, BTreeSet};

use lsdocs_plugin_sdk::doctree::{
    Custom, Document, Link, LinkTarget, List, ListItem, Node, Paragraph, PendingReference, Strong,
    plain_text, text,
};
use lsdocs_plugin_sdk::hooks::{
    Collection, DocumentOutput, EntryOf, Hook, InspectDocument, Priority, ProjectOutput, Rewrite,
    RewriteDocument, RunProject,
};
use lsdocs_plugin_sdk::links::{UrlTarget as Target, resolve_url as resolve};
use lsdocs_plugin_sdk::protocol::{Defines, Diagnostic, NodeDefinition, Severity, Stage};
use lsdocs_plugin_sdk::shape::{Inline, OutputPath, Target as TargetShape};
use lsdocs_plugin_sdk::{Context, Kind, Plugin, PluginError, PluginResult, Shape, relative_path};
use serde::{Deserialize, Serialize};
use serde_json::Value;

mod resolve;

pub use resolve::{LINK_ROLES, LINK_TARGETS, LinkRoleEntry, LinkTargetEntry, Resolve};

/// The collection of the files other plugins add to the output (a copied
/// image, say): `apply` takes them for files of the source directory, so a
/// link to one is not broken.
pub const STATIC_FILES: Collection<StaticFileEntry> = Collection::new("static-files");

/// One entry of the [`STATIC_FILES`] collection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Shape)]
pub struct StaticFileEntry {
    /// The file's path in the output.
    pub path: OutputPath,
}

/// What each document defines and links to, written by `collect`.
const PAGES: Collection<Page> = Collection::new("links-pages");

/// Each document's `title` metadata, written by `titles`.
const TITLES: Collection<Title> = Collection::new("links-titles");

/// The site's pages, anchors and backlinks, written once by `index`.
const INDEX: Collection<Index> = Collection::new("links-index");

/// The plugin, as registered with the host.
pub fn plugin() -> Plugin {
    Plugin::new("transform-links", env!("CARGO_PKG_VERSION"))
        .settings(|c| {
            lsdocs_plugin_sdk::config::settings_toml_keys(
                c,
                &[
                    ("check", lsdocs_plugin_sdk::config::Kind::Bool),
                    ("prefer", lsdocs_plugin_sdk::config::Kind::String),
                    ("backlinks", lsdocs_plugin_sdk::config::Kind::Bool),
                    ("backlinks_title", lsdocs_plugin_sdk::config::Kind::String),
                ],
            )
        })
        // The `backlinks` hook inserts `custom:backlinks` nodes.
        .defines(|_| Defines {
            nodes: vec![NodeDefinition {
                name: "custom:backlinks".into(),
                ..NodeDefinition::default()
            }],
            ..Defines::default()
        })
        .hook(
            // A document none of these kinds is in defines no anchor and
            // links nowhere: it is left out, and `titles` still lists it.
            // The heading's inline content (for its title) counts as the
            // heading. Late in the stage, so heading text is final.
            Hook::document("collect", Stage::Edit)
                .priority(Priority::LATE)
                .reads_nodes([
                    Kind::Section,
                    Kind::Heading,
                    Kind::Figure,
                    Kind::Anchor,
                    Kind::ObjectTarget,
                    Kind::PendingReference,
                    Kind::Link,
                ])
                .writes(&PAGES)
                .writes(&LINK_TARGETS),
            Collect,
        )
        .hook(
            // Reads no node kind, so it is sent every document: the pages
            // that exist, generated ones included.
            Hook::document("titles", Stage::Edit)
                .priority(Priority::LATE)
                .reads_metadata(&["title"])
                .writes(&TITLES),
            Titles,
        )
        .hook(
            Hook::project("index", Stage::Edit)
                .priority(750)
                .reads(&PAGES)
                .reads(&TITLES)
                .writes(&INDEX),
            BuildIndex,
        )
        .hook(
            // Every reference of every plugin, resolved against every
            // plugin's link targets. A title it inserts is declared as
            // text: a title with other inline kinds is not ordered
            // against their readers. After every hook that writes link
            // targets at a lower priority.
            Hook::document("resolve", Stage::Edit)
                .priority(800)
                .reads_nodes([Kind::PendingReference])
                .reads(&LINK_TARGETS)
                .reads(&LINK_ROLES)
                .writes_nodes([Kind::Link, Kind::Text, Kind::PendingReference]),
            Resolve,
        )
        .hook(
            // A document without these kinds has nothing to check. The
            // text it inserts fills empty links.
            Hook::document("apply", Stage::Edit)
                .priority(850)
                .reads_nodes([Kind::Link, Kind::Image])
                .reads(&INDEX)
                .reads(&STATIC_FILES)
                .writes_nodes([Kind::Link, Kind::Text]),
            Apply,
        )
        .hook(
            // Any page can be linked to, so this reads no node kind and is
            // sent every document. It runs after `apply`, so `apply` does
            // not check the backlinks' own links.
            Hook::document("backlinks", Stage::Edit)
                .priority(Priority::LAST)
                .reads(&INDEX)
                .writes_nodes([
                    Kind::Paragraph,
                    Kind::Strong,
                    Kind::Text,
                    Kind::List,
                    Kind::ListItem,
                    Kind::Link,
                ])
                .writes_custom(&["backlinks"]),
            Backlinks,
        )
        .cacheable()
}

/// What one document defines and links to.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Shape)]
struct Page {
    /// The text of its first heading.
    heading: Option<String>,
    /// Its anchors, with the title a cross-reference to them shows.
    anchors: BTreeMap<String, String>,
    /// The other documents it links to, sorted.
    links: Vec<String>,
    /// Labels it links to (and `std:ref` targets), resolved by `index`,
    /// sorted.
    labels: Vec<String>,
    /// The names of its `std:label` targets (as [`label_name`] makes them).
    names: Vec<String>,
}

/// One document's `title` metadata, if it is a string.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Shape)]
struct Title {
    title: Option<String>,
}

/// What a page shows of itself to links.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Shape)]
struct Entry {
    /// Its title: the `title` metadata, else its first heading, else its
    /// source path.
    title: String,
    /// Its anchors, with their titles.
    anchors: BTreeMap<String, String>,
}

/// The site, as `apply` and `backlinks` see it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Shape)]
struct Index {
    /// Every document, by source path.
    pages: BTreeMap<String, Entry>,
    /// The documents defining each anchor, in source order, those where it
    /// is a `std:label` first.
    defined_in: BTreeMap<String, Vec<String>>,
    /// The documents linking to each document, by path or by a label it
    /// defines first, in source order.
    backlinks: BTreeMap<String, Vec<String>>,
}

/// Records what each document defines and links to.
#[derive(Debug, Clone, Copy, Default)]
pub struct Collect;

impl InspectDocument for Collect {
    async fn run(
        &self,
        doc: &Document,
        out: &mut DocumentOutput,
        _ctx: &Context,
    ) -> PluginResult<()> {
        let mut page = Page::default();
        let mut links = BTreeSet::new();
        let mut labels = BTreeSet::new();
        for node in doc.descendants() {
            if page.heading.is_none()
                && let Node::Heading(h) = node
            {
                page.heading = Some(plain_text(&h.children));
            }
            if let Node::ObjectTarget(o) = node
                && o.domain == "std"
                && o.kind == "label"
            {
                page.names.push(label_name(&o.name));
            }
            // Anchors, with the title a cross-reference to them shows.
            let anchor = match node {
                Node::Section(s) => s.id.as_ref().map(|id| {
                    let title = match s.children.first() {
                        Some(Node::Heading(h)) => plain_text(&h.children),
                        _ => String::new(),
                    };
                    (id, title)
                }),
                Node::Heading(h) => h.id.as_ref().map(|id| (id, plain_text(&h.children))),
                Node::Figure(f) => f.id.as_ref().map(|id| (id, String::new())),
                Node::Anchor(a) => Some((&a.id, String::new())),
                Node::ObjectTarget(o) => Some((&o.id, o.display.clone().unwrap_or_default())),
                _ => None,
            };
            if let Node::PendingReference(r) = node
                && is_std_ref(r)
            {
                labels.insert(r.target.clone());
            }
            // Every anchor is a label, by its id; an object target is
            // also found by its own domain, kind and name.
            if let Node::ObjectTarget(o) = node {
                out.add(
                    &LINK_TARGETS,
                    local_target(
                        &doc.source,
                        &o.domain,
                        &o.kind,
                        &o.name,
                        &o.id,
                        o.display.as_deref(),
                    ),
                )?;
            }
            if let Some((id, title)) = anchor
                && !page.anchors.contains_key(id)
            {
                out.add(
                    &LINK_TARGETS,
                    LinkTargetEntry {
                        // An explicit label of this name wins.
                        priority: Some(1),
                        ..local_target(&doc.source, "std", "label", id, id, Some(&title))
                    },
                )?;
                page.anchors.insert(id.clone(), title);
            }
            if let Node::Link(l) = node {
                if let Some(LinkTarget {
                    document: None,
                    label: Some(label),
                    ..
                }) = &l.target
                {
                    labels.insert(label.clone());
                }
                let path = match &l.target {
                    Some(target) => target.document.clone(),
                    None => match resolve(&l.url, &doc.source) {
                        Target::Internal { path, .. } => path,
                        _ => None,
                    },
                };
                if let Some(path) = path.filter(|p| *p != doc.source) {
                    links.insert(path);
                }
            }
        }
        page.links = links.into_iter().collect();
        page.labels = labels.into_iter().collect();
        out.add(&PAGES, page)
    }
}

/// A `link-targets` entry for the anchor `id` of the document `source`.
fn local_target(
    source: &str,
    domain: &str,
    kind: &str,
    name: &str,
    id: &str,
    title: Option<&str>,
) -> LinkTargetEntry {
    LinkTargetEntry {
        domain: domain.to_owned(),
        kind: kind.to_owned(),
        name: name.to_owned(),
        target: TargetShape(LinkTarget {
            document: Some(source.to_owned()),
            anchor: Some(id.to_owned()),
            ..LinkTarget::default()
        }),
        title: title
            .filter(|t| !t.is_empty())
            .map(|t| Inline(vec![text(t)])),
        priority: None,
    }
}

/// Records each document's `title` metadata.
#[derive(Debug, Clone, Copy, Default)]
pub struct Titles;

impl InspectDocument for Titles {
    async fn run(
        &self,
        doc: &Document,
        out: &mut DocumentOutput,
        _ctx: &Context,
    ) -> PluginResult<()> {
        let title = doc
            .metadata
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_owned);
        out.add(&TITLES, Title { title })
    }
}

/// Builds the [`Index`] from every document's [`Page`] and [`Title`].
#[derive(Debug, Clone, Copy, Default)]
pub struct BuildIndex;

impl RunProject for BuildIndex {
    async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
        let pages = by_source(&ctx.entries(&PAGES)?);
        let titles = by_source(&ctx.entries(&TITLES)?);
        out.add(&INDEX, index(&pages, &titles))
    }
}

/// A collection's entries by the document they were written for; the
/// first one for a document wins.
fn by_source<T: Clone>(entries: &[EntryOf<T>]) -> BTreeMap<String, T> {
    let mut map = BTreeMap::new();
    for entry in entries {
        if let Some(source) = &entry.source {
            map.entry(source.clone())
                .or_insert_with(|| entry.value.clone());
        }
    }
    map
}

/// The [`Index`] `index` wrote.
fn read_index(ctx: &Context) -> PluginResult<std::sync::Arc<Vec<EntryOf<Index>>>> {
    let entries = ctx.entries(&INDEX)?;
    if entries.is_empty() {
        return Err(PluginError::new("the `links-index` collection is empty"));
    }
    Ok(entries)
}

/// The [`Index`] of the documents in `pages` and `titles` (`titles` has
/// every document; `pages` those with something to collect).
fn index(pages: &BTreeMap<String, Page>, titles: &BTreeMap<String, Title>) -> Index {
    let empty = Page::default();
    let sources: BTreeSet<&String> = pages.keys().chain(titles.keys()).collect();
    let mut index = Index::default();
    // The document that has the first `std:label` of each name.
    let mut names: BTreeMap<&str, &str> = BTreeMap::new();
    for source in sources {
        let page = pages.get(source).unwrap_or(&empty);
        let title = titles
            .get(source)
            .and_then(|t| t.title.clone())
            .or_else(|| page.heading.clone())
            .unwrap_or_else(|| source.clone());
        for id in page.anchors.keys() {
            index
                .defined_in
                .entry(id.clone())
                .or_default()
                .push(source.clone());
        }
        for name in &page.names {
            names.entry(name).or_insert(source);
        }
        index.pages.insert(
            source.clone(),
            Entry {
                title,
                anchors: page.anchors.clone(),
            },
        );
    }
    // An explicit label wins over another anchor of its id.
    for (id, documents) in &mut index.defined_in {
        let name = label_name(id);
        documents.sort_by_key(|d| !pages.get(d).is_some_and(|p| p.names.contains(&name)));
    }
    // Links to a page, or to a label it defines first.
    let mut backlinks: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (from, page) in pages {
        let mut targets: BTreeSet<&str> = page.links.iter().map(String::as_str).collect();
        for label in &page.labels {
            let named = names.get(label_name(label).as_str()).copied();
            targets.extend(named.or_else(|| index.label(label).first().copied()));
        }
        for target in targets.into_iter().filter(|t| *t != from) {
            backlinks
                .entry(target.to_owned())
                .or_default()
                .push(from.clone());
        }
    }
    index.backlinks = backlinks;
    index
}

/// Resolves, checks and fills in the links of each document.
#[derive(Debug, Clone, Copy, Default)]
pub struct Apply;

impl RewriteDocument for Apply {
    async fn run(
        &self,
        document: &mut Document,
        out: &mut DocumentOutput<Rewrite>,
        ctx: &Context,
    ) -> PluginResult<()> {
        let check = ctx
            .settings()
            .get("check")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let entries = read_index(ctx)?;
        let added = ctx.entries(&STATIC_FILES)?;
        let added = added.iter().map(|e| e.value.path.0.as_str());
        let files = ctx.project().files.iter().map(String::as_str);
        let site = Site {
            files: files.chain(added).collect(),
            index: &entries[0].value,
        };
        let mut diagnostics = Vec::new();
        let source = document.source.clone();
        visit(&mut document.children, &mut |node| {
            site.link(node, &source, check, &mut diagnostics)
        });
        for diagnostic in diagnostics {
            out.diagnostic(diagnostic);
        }
        Ok(())
    }
}

/// Adds the list of pages linking to each document, if enabled.
#[derive(Debug, Clone, Copy, Default)]
pub struct Backlinks;

impl RewriteDocument for Backlinks {
    async fn run(
        &self,
        document: &mut Document,
        _out: &mut DocumentOutput<Rewrite>,
        ctx: &Context,
    ) -> PluginResult<()> {
        let options = ctx.settings();
        if !options
            .get("backlinks")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return Ok(());
        }
        let heading = options
            .get("backlinks_title")
            .and_then(Value::as_str)
            .unwrap_or("Pages linking here");
        let entries = read_index(ctx)?;
        if let Some(node) = backlinks(&entries[0].value, &document.source, heading) {
            document.children.push(node);
        }
        Ok(())
    }
}

/// Whether `r` is a `std:ref`, which this plugin resolves.
fn is_std_ref(r: &PendingReference) -> bool {
    r.domain == "std" && r.role == "ref"
}

/// A label's name as references match it: lower-cased, its spaces one.
fn label_name(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

impl Index {
    /// The documents defining the anchor `label`, in source order.
    fn label(&self, label: &str) -> Vec<&str> {
        self.defined_in
            .get(label)
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect()
    }
}

/// What `apply` knows about the whole site.
struct Site<'a> {
    /// Every source file, and those plugins add to the output.
    files: BTreeSet<&'a str>,
    /// Every document.
    index: &'a Index,
}

impl Site<'_> {
    fn page(&self, source: &str) -> Option<&Entry> {
        self.index.pages.get(source)
    }

    fn exists(&self, path: &str) -> bool {
        if self.page(path).is_some() || self.files.contains(path) {
            return true;
        }
        // A directory link such as `guide/` is fine if anything is inside.
        path.ends_with('/') && self.files.iter().any(|f| f.starts_with(path))
    }

    /// Checks one link or image, resolves a link's label, and fills in an
    /// empty link's text.
    fn link(&self, node: &mut Node, source: &str, check: bool, out: &mut Vec<Diagnostic>) {
        let span = node.span();
        let warn = |out: &mut Vec<Diagnostic>, code: &str, message: String| {
            out.push(Diagnostic {
                severity: Severity::Warning,
                message,
                span,
                code: Some(code.into()),
                ..Diagnostic::default()
            });
        };
        // A label names an anchor anywhere in the site.
        if let Node::Link(link) = node
            && let Some(target) = &mut link.target
            && let Some(label) = target.label.clone()
        {
            let found = self.index.label(&label);
            match found.as_slice() {
                [] => {
                    if check {
                        warn(out, "broken-label", format!("no anchor is named `{label}`"));
                    }
                    return;
                }
                [_, ..] => {
                    if found.len() > 1 && check {
                        warn(
                            out,
                            "ambiguous-label",
                            format!(
                                "`{label}` is defined in {}; using `{}`",
                                found.join(", "),
                                found[0]
                            ),
                        );
                    }
                    target.document = Some(found[0].to_owned());
                    target.anchor = Some(label);
                    target.label = None;
                }
            }
        }
        let (url, target, is_image) = match node {
            Node::Link(l) => (l.url.as_str(), l.target.as_ref(), false),
            Node::Image(i) => (i.url.as_str(), None, true),
            _ => return,
        };
        let (path, fragment) = match target {
            Some(target) => (
                target.document.clone().unwrap_or_else(|| source.to_owned()),
                target.anchor.clone(),
            ),
            None => match resolve(url, source) {
                Target::External => return,
                Target::Outside => {
                    if check {
                        warn(
                            out,
                            "broken-link",
                            format!("`{url}` points outside the site"),
                        );
                    }
                    return;
                }
                Target::Internal { path, fragment } => {
                    (path.unwrap_or_else(|| source.to_owned()), fragment)
                }
            },
        };
        if check && !self.exists(&path) {
            let what = if is_image { "image" } else { "link target" };
            warn(
                out,
                "broken-link",
                format!("{what} `{path}` does not exist"),
            );
            return;
        }
        let page = self.page(&path);
        let anchor_title = match (&fragment, page) {
            (Some(fragment), Some(page)) => match page.anchors.get(fragment) {
                Some(title) => Some(title.as_str()),
                None => {
                    if check {
                        warn(
                            out,
                            "broken-anchor",
                            format!("`{path}` has no anchor `#{fragment}`"),
                        );
                    }
                    return;
                }
            },
            _ => None,
        };
        // Cross-reference: an empty link takes its target's title, or the
        // name of an anchor without one.
        if let Node::Link(link) = node
            && link.children.is_empty()
        {
            let title = match &fragment {
                Some(name) => anchor_title.filter(|t| !t.is_empty()).or(Some(name)),
                None => page.map(|p| p.title.as_str()),
            };
            if let Some(title) = title.filter(|t| !t.is_empty()) {
                link.children.push(text(title));
            }
        }
    }
}

/// A `custom:backlinks` node listing the documents that link to `source`,
/// or `None` if none do.
fn backlinks(index: &Index, source: &str, heading: &str) -> Option<Node> {
    let items: Vec<Node> = index
        .backlinks
        .get(source)
        .into_iter()
        .flatten()
        .map(|from| {
            let title = index.pages.get(from).map_or(from.as_str(), |p| &p.title);
            ListItem {
                children: vec![Node::Paragraph(Paragraph {
                    children: vec![Node::Link(Link {
                        url: relative_path(source, from),
                        target: Some(LinkTarget {
                            document: Some(from.clone()),
                            ..LinkTarget::default()
                        }),
                        children: vec![text(title)],
                        ..Link::default()
                    })],
                    ..Paragraph::default()
                })],
                ..ListItem::default()
            }
            .into()
        })
        .collect();
    if items.is_empty() {
        return None;
    }
    Some(Node::Custom(Custom {
        kind: "backlinks".into(),
        attrs: BTreeMap::new(),
        children: vec![
            Node::Paragraph(Paragraph {
                children: vec![Node::Strong(Strong {
                    children: vec![text(heading)],
                    ..Strong::default()
                })],
                ..Paragraph::default()
            }),
            Node::List(List {
                children: items,
                ..List::default()
            }),
        ],
        span: None,
    }))
}

/// Calls `f` on every node, parents before children.
fn visit(nodes: &mut [Node], f: &mut impl FnMut(&mut Node)) {
    for node in nodes {
        f(node);
        if let Some(children) = node.children_mut() {
            visit(children, f);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use lsdocs_plugin_sdk::doctree::{Document, Heading, Image, Span};
    use lsdocs_plugin_sdk::protocol::{InitializeParams, ProjectInfo};
    use lsdocs_plugin_sdk::testing;
    use serde_json::json;

    #[test]
    fn declares_hooks() {
        let plugin = plugin();
        let setup = plugin.setup(&InitializeParams::default()).unwrap();
        let caps = plugin.capabilities_for(&setup);
        let pages = json!({ "collection": {
            "name": "links-pages",
            "shape": { "record": {
                "heading": { "optional": "string" },
                "anchors": { "map": "string" },
                "links": { "list": "string" },
                "labels": { "list": "string" },
                "names": { "list": "string" },
            } },
        } });
        let titles = json!({ "collection": {
            "name": "links-titles",
            "shape": { "record": { "title": { "optional": "string" } } },
        } });
        let index = json!({ "collection": {
            "name": "links-index",
            "shape": { "record": {
                "pages": { "map": { "record": {
                    "title": "string",
                    "anchors": { "map": "string" },
                } } },
                "defined_in": { "map": { "list": "string" } },
                "backlinks": { "map": { "list": "string" } },
            } },
        } });
        let targets = json!({ "collection": {
            "name": "link-targets",
            "shape": { "record": {
                "domain": "string",
                "kind": "string",
                "name": "string",
                "target": "target",
                "title": { "optional": "inline" },
                "priority": { "optional": "integer" },
            } },
        } });
        assert_eq!(
            serde_json::to_value(&caps.hooks).unwrap(),
            json!([
                {
                    "id": "collect",
                    "priority": 700,
                    "scope": "document",
                    "stage": "edit",
                    "reads": [
                        { "node": "section" },
                        { "node": "heading" },
                        { "node": "figure" },
                        { "node": "anchor" },
                        { "node": "object_target" },
                        { "node": "pending_reference" },
                        { "node": "link" },
                    ],
                    "writes": [pages, targets],
                },
                {
                    "id": "titles",
                    "priority": 700,
                    "scope": "document",
                    "stage": "edit",
                    "reads": [{ "metadata": "title" }],
                    "writes": [titles],
                },
                {
                    "id": "index",
                    "priority": 750,
                    "scope": "project",
                    "stage": "edit",
                    "reads": [pages, titles],
                    "writes": [index],
                },
                {
                    "id": "resolve",
                    "priority": 800,
                    "scope": "document",
                    "stage": "edit",
                    "reads": [
                        { "node": "pending_reference" },
                        targets,
                        { "collection": {
                            "name": "link-roles",
                            "shape": { "record": {
                                "domain": "string",
                                "role": "string",
                                "kinds": { "list": "string" },
                                "domains": { "list": "string" }
                            } }
                        } },
                    ],
                    "writes": [
                        { "node": "link" },
                        { "node": "text" },
                        { "node": "pending_reference" },
                    ],
                },
                {
                    "id": "apply",
                    "priority": 850,
                    "scope": "document",
                    "stage": "edit",
                    "reads": [
                        { "node": "link" },
                        { "node": "image" },
                        index,
                        { "collection": {
                            "name": "static-files",
                            "shape": { "record": { "path": "output-path" } },
                        } },
                    ],
                    "writes": [{ "node": "link" }, { "node": "text" }],
                },
                {
                    "id": "backlinks",
                    "priority": 900,
                    "scope": "document",
                    "stage": "edit",
                    "reads": [index],
                    "writes": [
                        { "node": "paragraph" },
                        { "node": "strong" },
                        { "node": "text" },
                        { "node": "list" },
                        { "node": "list_item" },
                        { "node": "link" },
                        { "node": "custom:backlinks" },
                    ],
                },
            ])
        );
        assert_eq!(
            serde_json::to_value(&caps.defines).unwrap(),
            json!({ "nodes": [{ "name": "custom:backlinks" }] })
        );
    }

    #[test]
    fn collect_reads_heading_text_after_rewriters() {
        // Hooks that rewrite heading text (substitutions, roles) run at
        // the default priority or lower: `collect` and `titles` see their
        // result, and the rest follow in the order they depend on.
        let plugin = plugin();
        let setup = plugin.setup(&InitializeParams::default()).unwrap();
        let caps = plugin.capabilities_for(&setup);
        let order: Vec<(&str, u16)> = caps
            .hooks
            .iter()
            .map(|h| (h.id.as_str(), h.priority))
            .collect();
        let ids: Vec<&str> = order.iter().map(|(id, _)| *id).collect();
        assert_eq!(
            ids,
            [
                "collect",
                "titles",
                "index",
                "resolve",
                "apply",
                "backlinks"
            ]
        );
        assert!(order[0].1 >= Priority::LATE && order[1].1 >= Priority::LATE);
        assert!(order[1..].windows(2).all(|w| w[0].1 < w[1].1), "{order:?}");
    }

    fn heading(level: u8, id: &str, title: &str) -> Node {
        Node::Heading(Heading {
            level,
            id: Some(id.into()),
            children: vec![text(title)],
            ..Heading::default()
        })
    }

    fn link(url: &str, label: &str, at: u32) -> Node {
        Node::Paragraph(Paragraph {
            children: vec![Node::Link(Link {
                span: Some(Span::new(at, at + 1)),
                url: url.into(),
                children: if label.is_empty() {
                    vec![]
                } else {
                    vec![text(label)]
                },
                ..Link::default()
            })],
            ..Paragraph::default()
        })
    }

    fn site() -> Vec<Document> {
        let mut index = Document::new("index.md");
        index.children = vec![
            heading(1, "home", "Home"),
            link("guide/setup.md", "setup", 1),
            link("guide/setup.md#install", "", 2),
            link("missing.md", "gone", 3),
            link("guide/setup.md#nope", "bad anchor", 4),
            link("#home", "", 5),
            link("https://example.com/missing.md", "ext", 6),
            Node::Image(Image {
                span: Some(Span::new(7, 8)),
                url: "img/none.png".into(),
                ..Image::default()
            }),
        ];
        let mut setup = Document::new("guide/setup.md");
        setup.metadata.insert("title".into(), json!("Setup"));
        setup.children = vec![
            heading(1, "setup", "Set up"),
            heading(2, "install", "Installing"),
            link("../index.md", "", 1),
            link("../img/logo.svg", "logo", 2),
        ];
        vec![index, setup]
    }

    async fn build(options: Value) -> Vec<(Document, Vec<Diagnostic>)> {
        let plugin = plugin();
        let init = lsdocs_plugin_sdk::Setup::with_settings(
            InitializeParams {
                project: ProjectInfo {
                    files: ["guide/setup.md", "img/logo.svg", "index.md"]
                        .map(String::from)
                        .to_vec(),
                    ..ProjectInfo::default()
                },
                ..InitializeParams::default()
            },
            options,
        );
        testing::run_hooks_in(&plugin, &testing::context(&init), site())
            .await
            .unwrap()
    }

    /// Adds a file to the output, as another plugin may.
    struct AddFile;

    impl RunProject for AddFile {
        async fn run(&self, out: &mut ProjectOutput, _ctx: &Context) -> PluginResult<()> {
            let path = "img/none.png".into();
            out.add(&STATIC_FILES, StaticFileEntry { path })
        }
    }

    #[tokio::test]
    async fn files_plugins_add_exist() {
        let add = Hook::project("add", Stage::Generate).writes(&STATIC_FILES);
        let init =
            lsdocs_plugin_sdk::Setup::with_settings(InitializeParams::default(), Value::Null);
        let mut page = Document::new("a.md");
        page.children = ["img/none.png", "img/other.png"]
            .map(|url| {
                Node::Image(Image {
                    url: url.into(),
                    ..Image::default()
                })
            })
            .to_vec();
        let plugin = plugin().hook(add, AddFile);
        let out = testing::run_hooks_in(&plugin, &testing::context(&init), vec![page])
            .await
            .unwrap();
        let messages: Vec<&str> = out[0].1.iter().map(|d| d.message.as_str()).collect();
        assert_eq!(messages, ["image `img/other.png` does not exist"]);
    }

    fn texts(doc: &Document) -> Vec<String> {
        doc.descendants()
            .filter_map(|n| match n {
                Node::Link(l) => Some(format!("{}={}", l.url, plain_text(&l.children))),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn checks_links_and_fills_cross_references() {
        let out = build(Value::Null).await;
        let (index, diagnostics) = &out[0];
        assert_eq!(
            texts(index),
            [
                "guide/setup.md=setup",
                "guide/setup.md#install=Installing",
                "missing.md=gone",
                "guide/setup.md#nope=bad anchor",
                "#home=Home",
                "https://example.com/missing.md=ext",
            ]
        );
        let found: Vec<_> = diagnostics
            .iter()
            .map(|d| {
                format!(
                    "{}@{}: {}",
                    d.code.as_deref().unwrap(),
                    d.span.unwrap().start,
                    d.message
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                "broken-link@3: link target `missing.md` does not exist",
                "broken-anchor@4: `guide/setup.md` has no anchor `#nope`",
                "broken-link@7: image `img/none.png` does not exist",
            ]
        );
        let (setup, diagnostics) = &out[1];
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(texts(setup), ["../index.md=Home", "../img/logo.svg=logo"]);
        assert!(
            !setup
                .children
                .iter()
                .any(|n| n.kind() == "custom:backlinks")
        );
    }

    #[tokio::test]
    async fn label_links_count_as_backlinks() {
        use lsdocs_plugin_sdk::doctree::{LinkTarget, Section};
        let mut a = Document::new("a.rst");
        a.children = vec![Node::Paragraph(Paragraph {
            children: vec![Node::Link(Link {
                target: Some(LinkTarget {
                    label: Some("intro".into()),
                    ..LinkTarget::default()
                }),
                ..Link::default()
            })],
            ..Paragraph::default()
        })];
        let mut b = Document::new("b.rst");
        b.children = vec![Node::Section(Section {
            id: Some("intro".into()),
            children: vec![heading(1, "", "Introduction")],
            ..Section::default()
        })];
        let init = lsdocs_plugin_sdk::Setup::with_settings(
            InitializeParams {
                project: ProjectInfo {
                    files: vec!["a.rst".into(), "b.rst".into()],
                    ..ProjectInfo::default()
                },
                ..InitializeParams::default()
            },
            json!({"backlinks": true}),
        );
        let out = testing::run_hooks_in(&plugin(), &testing::context(&init), vec![a, b])
            .await
            .unwrap();
        let backlinks =
            |doc: &Document| doc.children.iter().any(|n| n.kind() == "custom:backlinks");
        assert!(!backlinks(&out[0].0));
        assert!(backlinks(&out[1].0));
        assert_eq!(texts(&out[1].0).last().unwrap(), "a.rst=a.rst");
    }

    #[tokio::test]
    async fn targets_and_labels() {
        use lsdocs_plugin_sdk::doctree::{Anchor, LinkTarget, Section};
        let target_link = |at: u32, target: LinkTarget| {
            Node::Paragraph(Paragraph {
                children: vec![Node::Link(Link {
                    span: Some(Span::new(at, at + 1)),
                    // The URL is not used when there is a target.
                    url: "ignored.md".into(),
                    target: Some(target),
                    ..Link::default()
                })],
                ..Paragraph::default()
            })
        };
        let mut a = Document::new("a.rst");
        a.children = vec![
            target_link(
                1,
                LinkTarget {
                    label: Some("intro".into()),
                    ..LinkTarget::default()
                },
            ),
            target_link(
                2,
                LinkTarget {
                    document: Some("b.rst".into()),
                    anchor: Some("intro".into()),
                    label: None,
                    url: None,
                },
            ),
            target_link(
                3,
                LinkTarget {
                    label: Some("nowhere".into()),
                    ..LinkTarget::default()
                },
            ),
            target_link(
                4,
                LinkTarget {
                    label: Some("dup".into()),
                    ..LinkTarget::default()
                },
            ),
            Node::Anchor(Anchor {
                id: "dup".into(),
                ..Anchor::default()
            }),
        ];
        let mut b = Document::new("b.rst");
        b.children = vec![
            Node::Section(Section {
                id: Some("intro".into()),
                children: vec![heading(1, "", "Introduction")],
                ..Section::default()
            }),
            Node::Anchor(Anchor {
                id: "dup".into(),
                ..Anchor::default()
            }),
        ];
        let init = lsdocs_plugin_sdk::Setup::with_settings(
            InitializeParams {
                project: ProjectInfo {
                    files: vec!["a.rst".into(), "b.rst".into()],
                    ..ProjectInfo::default()
                },
                ..InitializeParams::default()
            },
            serde_json::Value::Null,
        );
        let mut out = testing::run_hooks_in(&plugin(), &testing::context(&init), vec![a, b])
            .await
            .unwrap();
        let (a, diagnostics) = out.remove(0);
        let links: Vec<_> = a
            .descendants()
            .filter_map(|n| match n {
                Node::Link(l) => Some((l.target.clone().unwrap(), plain_text(&l.children))),
                _ => None,
            })
            .collect();
        let resolved = LinkTarget {
            document: Some("b.rst".into()),
            anchor: Some("intro".into()),
            label: None,
            url: None,
        };
        // The label is resolved, and the section's title fills in both.
        assert_eq!(links[0], (resolved.clone(), "Introduction".into()));
        assert_eq!(links[1], (resolved, "Introduction".into()));
        assert_eq!(links[3].0.document.as_deref(), Some("a.rst"));
        let codes: Vec<_> = diagnostics
            .iter()
            .map(|d| format!("{}@{}", d.code.as_deref().unwrap(), d.span.unwrap().start))
            .collect();
        assert_eq!(codes, ["broken-label@3", "ambiguous-label@4"]);
    }

    #[tokio::test]
    async fn pending_std_refs() {
        use lsdocs_plugin_sdk::doctree::{LinkTarget, ObjectTarget, PendingReference};
        let pending = |domain: &str, target: &str, at: u32| {
            Node::Paragraph(Paragraph {
                children: vec![Node::PendingReference(PendingReference {
                    span: Some(Span::new(at, at + 1)),
                    domain: domain.into(),
                    role: "ref".into(),
                    target: target.into(),
                    ..PendingReference::default()
                })],
                ..Paragraph::default()
            })
        };
        let mut a = Document::new("a.rst");
        a.children = vec![
            pending("std", "setup", 1),
            pending("std", "nowhere", 2),
            pending("py", "setup", 3),
            Node::Paragraph(Paragraph {
                children: vec![Node::Link(Link {
                    url: "b.rst#os-path-join".into(),
                    span: Some(Span::new(4, 5)),
                    children: vec![text("join")],
                    ..Link::default()
                })],
                ..Paragraph::default()
            }),
        ];
        let mut b = Document::new("b.rst");
        b.children = vec![
            Node::ObjectTarget(ObjectTarget {
                id: "setup".into(),
                domain: "std".into(),
                kind: "label".into(),
                name: "setup".into(),
                display: Some("Setting up".into()),
                ..ObjectTarget::default()
            }),
            Node::ObjectTarget(ObjectTarget {
                id: "os-path-join".into(),
                domain: "py".into(),
                kind: "function".into(),
                name: "os.path.join".into(),
                ..ObjectTarget::default()
            }),
        ];
        let init = lsdocs_plugin_sdk::Setup::with_settings(
            InitializeParams {
                project: ProjectInfo {
                    files: vec!["a.rst".into(), "b.rst".into()],
                    ..ProjectInfo::default()
                },
                ..InitializeParams::default()
            },
            serde_json::Value::Null,
        );
        let mut out = testing::run_hooks_in(&plugin(), &testing::context(&init), vec![a, b])
            .await
            .unwrap();
        let (a, diagnostics) = out.remove(0);
        // The std:ref resolves to the object target, with its display name.
        let Node::Paragraph(p) = &a.children[0] else {
            panic!()
        };
        let Node::Link(link) = &p.children[0] else {
            panic!("{p:?}")
        };
        assert_eq!(
            link.target,
            Some(LinkTarget {
                document: Some("b.rst".into()),
                anchor: Some("setup".into()),
                label: None,
                url: None,
            })
        );
        assert_eq!(plain_text(&link.children), "Setting up");
        // A miss, and another domain's reference, are left for others.
        for i in [1, 2] {
            let Node::Paragraph(p) = &a.children[i] else {
                panic!()
            };
            assert!(matches!(p.children[0], Node::PendingReference(_)), "{p:?}");
        }
        // Object targets are anchors: no broken-anchor, and no warning at all.
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[tokio::test]
    async fn std_refs_find_labels_by_name() {
        use lsdocs_plugin_sdk::doctree::{Anchor, ObjectTarget, PendingReference};
        // As written (rst ids are made from names), and untitled with
        // text of its own (a figure's caption).
        let pending = |target: &str, shown: &[&str]| {
            Node::Paragraph(Paragraph {
                children: vec![Node::PendingReference(PendingReference {
                    domain: "std".into(),
                    role: "ref".into(),
                    target: target.into(),
                    children: shown.iter().map(|t| text(*t)).collect(),
                    ..PendingReference::default()
                })],
                ..Paragraph::default()
            })
        };
        let mut a = Document::new("a.rst");
        a.children = vec![pending("My  Label", &[]), pending("fig", &["The caption."])];
        let mut b = Document::new("b.rst");
        b.children = vec![
            Node::ObjectTarget(ObjectTarget {
                id: "my-label".into(),
                domain: "std".into(),
                kind: "label".into(),
                name: "my label".into(),
                display: Some("Title".into()),
                ..ObjectTarget::default()
            }),
            Node::Anchor(Anchor {
                id: "fig".into(),
                ..Anchor::default()
            }),
        ];
        let init = lsdocs_plugin_sdk::Setup::with_settings(
            InitializeParams {
                project: ProjectInfo {
                    files: vec!["a.rst".into(), "b.rst".into()],
                    ..ProjectInfo::default()
                },
                ..InitializeParams::default()
            },
            serde_json::Value::Null,
        );
        let mut out = testing::run_hooks_in(&plugin(), &testing::context(&init), vec![a, b])
            .await
            .unwrap();
        let (a, diagnostics) = out.remove(0);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let shown: Vec<_> = a
            .children
            .iter()
            .map(|p| match &p.children()[0] {
                Node::Link(l) => {
                    let t = l.target.clone().unwrap_or_default();
                    format!(
                        "{}#{} {}",
                        t.document.unwrap_or_default(),
                        t.anchor.unwrap_or_default(),
                        plain_text(&l.children)
                    )
                }
                n => panic!("{n:?}"),
            })
            .collect();
        assert_eq!(shown, ["b.rst#my-label Title", "b.rst#fig The caption."]);
    }

    /// A label wins over a heading of the same id on a page before it, and
    /// one with no title shows its name.
    #[tokio::test]
    async fn labels_win_over_other_ids() {
        use lsdocs_plugin_sdk::doctree::{ObjectTarget, PendingReference};
        let mut a = Document::new("a.md");
        a.children = vec![
            Node::Heading(Heading {
                level: 2,
                id: Some("usage".into()),
                children: vec![text("Another")],
                ..Heading::default()
            }),
            Node::Paragraph(Paragraph {
                children: vec![Node::PendingReference(PendingReference {
                    domain: "std".into(),
                    role: "ref".into(),
                    target: "usage".into(),
                    ..PendingReference::default()
                })],
                ..Paragraph::default()
            }),
        ];
        a.children.push(Node::Paragraph(Paragraph {
            children: vec![Node::Link(Link {
                target: Some(LinkTarget {
                    label: Some("usage".into()),
                    ..LinkTarget::default()
                }),
                ..Link::default()
            })],
            ..Paragraph::default()
        }));
        let mut b = Document::new("b.md");
        b.children = vec![Node::ObjectTarget(ObjectTarget {
            id: "usage".into(),
            domain: "std".into(),
            kind: "label".into(),
            name: "usage".into(),
            ..ObjectTarget::default()
        })];
        let init = lsdocs_plugin_sdk::Setup::with_settings(
            InitializeParams {
                project: ProjectInfo {
                    files: vec!["a.md".into(), "b.md".into()],
                    ..ProjectInfo::default()
                },
                ..InitializeParams::default()
            },
            json!({"backlinks": true}),
        );
        let out = testing::run_hooks_in(&plugin(), &testing::context(&init), vec![a, b])
            .await
            .unwrap();
        let Node::Link(link) = &out[0].0.children[1].children()[0] else {
            panic!("{:?}", out[0].0)
        };
        let target = link.target.clone().unwrap();
        assert_eq!(target.document.as_deref(), Some("b.md"));
        assert_eq!(plain_text(&link.children), "usage");
        let Node::Link(link) = &out[0].0.children[2].children()[0] else {
            panic!("{:?}", out[0].0)
        };
        let target = link.target.clone().unwrap();
        assert_eq!(target.document.as_deref(), Some("b.md"));
        let codes: Vec<_> = out[0].1.iter().map(|d| d.code.as_deref()).collect();
        assert_eq!(codes, [Some("ambiguous-label")]);
        let last = out[1].0.children.last().unwrap();
        assert_eq!(last.kind(), "custom:backlinks");
    }

    #[tokio::test]
    async fn pages_without_anchors_or_links_count() {
        // `plain.md` has no node kind `collect` reads (it is not sent
        // it), and no source file: it exists, and is titled, through
        // `titles` alone.
        let mut index = Document::new("index.md");
        index.children = vec![link("plain.md", "", 1), link("bare.md", "", 2)];
        let mut plain = Document::new("plain.md");
        plain.metadata.insert("title".into(), json!("Plain"));
        plain.children = vec![Node::Paragraph(Paragraph {
            children: vec![text("Just text.")],
            ..Paragraph::default()
        })];
        let bare = Document::new("bare.md");
        let init = lsdocs_plugin_sdk::Setup::with_settings(
            InitializeParams::default(),
            json!({"backlinks": true}),
        );
        let out = testing::run_hooks_in(
            &plugin(),
            &testing::context(&init),
            vec![index, plain, bare],
        )
        .await
        .unwrap();
        let (index, diagnostics) = &out[0];
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(texts(index), ["plain.md=Plain", "bare.md=bare.md"]);
        for (doc, _) in &out[1..] {
            assert_eq!(texts(doc).last().unwrap(), "index.md=index.md");
        }
    }

    #[tokio::test]
    async fn backlinks_list_linking_pages() {
        let out = build(json!({"backlinks": true, "check": false})).await;
        let (index, diagnostics) = &out[0];
        assert!(diagnostics.is_empty());
        let (setup, _) = &out[1];
        let Some(Node::Custom(backlinks)) = setup.children.last() else {
            panic!("{setup:?}")
        };
        assert_eq!(backlinks.kind, "backlinks");
        assert_eq!(plain_text(&backlinks.children[..1]), "Pages linking here");
        assert_eq!(texts(setup).last().unwrap(), "../index.md=Home");
        // The home page is linked from setup too.
        let Some(Node::Custom(back)) = index.children.last() else {
            panic!()
        };
        assert_eq!(plain_text(&back.children[1..]), "Setup");
    }
}
