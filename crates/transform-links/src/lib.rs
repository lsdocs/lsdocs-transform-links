//! First-party transformer for links between documents.
//!
//! The collect pass records each document's title, the anchors it defines
//! (ids of sections, headings, figures and `anchor` nodes) and the
//! documents it links to. The apply pass then, for every document:
//!
//! - **Resolves labels.** A link whose `target` is a `label` gets the
//!   document defining that anchor (`broken-label` if none does,
//!   `ambiguous-label` if several do; the first in source order wins).
//! - **Resolves `std:ref` references.** A `PendingReference` with domain
//!   `std` and role `ref` whose target is an anchor's id (an
//!   `ObjectTarget`'s included), or a `std:label` `ObjectTarget`'s name
//!   (compared lower-cased, spaces collapsed), becomes a label link, as
//!   above. One nothing names is left alone, for a later resolver such as
//!   `ext-ref`;
//!   the host reports what is left.
//! - **Checks links and images.** A link to a file that does not exist under
//!   the source directory is reported as a `broken-link` warning; an anchor
//!   the target document does not define is a `broken-anchor` warning.
//!   External URLs are not checked.
//! - **Fills in cross-references.** A link with no text, such as
//!   `[](guide.md#setup)`, gets the title of the heading it points to, or of
//!   the page if it has no fragment.
//! - **Adds backlinks** (if enabled): a `custom:backlinks` node at the end of
//!   the document listing the pages that link to it, by path or by a
//!   label it defines.
//!
//! Options:
//!
//! | Option | Default | Meaning |
//! |---|---|---|
//! | `check` | `true` | Report broken links and anchors. |
//! | `backlinks` | `false` | Add the list of pages linking here. |
//! | `backlinks_title` | `"Pages linking here"` | Text shown above that list. |
//!
//! A link's `target`, set by the host or the parser, says where it points;
//! links without one (and images) are resolved from their URL, relative to
//! the linking document or, if they start with `/`, to the source
//! directory.

use std::collections::{BTreeMap, BTreeSet};

use lsdocs_plugin_sdk::doctree::{
    Custom, Link, LinkTarget, List, ListItem, Node, Paragraph, PendingReference, Strong,
    plain_text, text,
};
use lsdocs_plugin_sdk::links::{UrlTarget as Target, resolve_url as resolve};
use lsdocs_plugin_sdk::protocol::{
    Diagnostic, ParseTransformEachParams, ParseTransformEachResult, RenderTransformEachParams,
    RenderTransformEachResult, Severity,
};
use lsdocs_plugin_sdk::{Context, Plugin, PluginResult, Transformer, relative_path};
use serde_json::{Value, json};

/// The plugin, as registered with the host.
pub fn plugin() -> Plugin {
    Plugin::new("transform-links", env!("CARGO_PKG_VERSION"))
        .settings(|c| {
            lsdocs_plugin_sdk::config::settings_toml_keys(
                c,
                &[
                    ("check", lsdocs_plugin_sdk::config::Kind::Bool),
                    ("backlinks", lsdocs_plugin_sdk::config::Kind::Bool),
                    ("backlinks_title", lsdocs_plugin_sdk::config::Kind::String),
                ],
            )
        })
        .transformer(Links)
        .cacheable()
}

/// The links transformer.
#[derive(Debug, Clone, Copy, Default)]
pub struct Links;

impl Transformer for Links {
    const READS: bool = true;

    async fn read(
        &self,
        params: ParseTransformEachParams,
        _ctx: &Context,
    ) -> PluginResult<ParseTransformEachResult> {
        let doc = &params.document;
        let mut anchors = serde_json::Map::new();
        let mut links = BTreeSet::new();
        // Labels linked to, resolved to documents in the apply pass.
        let mut labels = BTreeSet::new();
        // Labels by name (`std:ref` targets are names, as written), to ids.
        let mut names = serde_json::Map::new();
        for node in doc.descendants() {
            if let Node::ObjectTarget(o) = node
                && o.domain == "std"
                && o.kind == "label"
            {
                names.entry(label_name(&o.name)).or_insert(json!(o.id));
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
            if let Some((id, title)) = anchor {
                anchors.entry(id.clone()).or_insert(json!(title));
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
        Ok(ParseTransformEachResult {
            data: json!({
                "title": doc.title().unwrap_or_else(|| doc.source.clone()),
                "anchors": anchors,
                "links": links,
                "labels": labels,
                "names": names,
            }),
            diagnostics: vec![],
            dependencies: vec![],
        })
    }

    async fn apply(
        &self,
        params: RenderTransformEachParams,
        ctx: &Context,
    ) -> PluginResult<RenderTransformEachResult> {
        let options = ctx.settings();
        let flag = |name, default| {
            options
                .get(name)
                .and_then(Value::as_bool)
                .unwrap_or(default)
        };
        let site = Site {
            files: ctx.project().files.iter().map(String::as_str).collect(),
            pages: params.collected.as_object(),
        };
        let mut document = params.document;
        let mut diagnostics = Vec::new();
        let source = document.source.clone();
        visit(&mut document.children, &mut |node| {
            site.link(node, &source, flag("check", true), &mut diagnostics)
        });
        if flag("backlinks", false) {
            let heading = options
                .get("backlinks_title")
                .and_then(Value::as_str)
                .unwrap_or("Pages linking here");
            if let Some(node) = site.backlinks(&source, heading) {
                document.children.push(node);
            }
        }
        Ok(RenderTransformEachResult {
            document,
            diagnostics,
            dependencies: vec![],
        })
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

/// What the apply pass knows about the whole site.
struct Site<'a> {
    /// Every source file.
    files: BTreeSet<&'a str>,
    /// Collected data of every document, by source path.
    pages: Option<&'a serde_json::Map<String, Value>>,
}

impl Site<'_> {
    fn page(&self, source: &str) -> Option<&Value> {
        self.pages?.get(source)
    }

    fn exists(&self, path: &str) -> bool {
        if self.page(path).is_some() || self.files.contains(path) {
            return true;
        }
        // A directory link such as `guide/` is fine if anything is inside.
        path.ends_with('/') && self.files.iter().any(|f| f.starts_with(path))
    }

    /// The anchor a `std:ref` to `target` points to: an anchor of that id,
    /// else the first label of that name.
    fn ref_anchor(&self, target: &str) -> Option<String> {
        if !self.label(target).is_empty() {
            return Some(target.to_owned());
        }
        let name = label_name(target);
        self.pages?
            .values()
            .find_map(|page| page["names"].get(&name)?.as_str().map(str::to_owned))
    }

    /// The documents defining the anchor `label`, in source order.
    fn label(&self, label: &str) -> Vec<&str> {
        self.pages
            .into_iter()
            .flatten()
            .filter(|(_, page)| page["anchors"].get(label).is_some())
            .map(|(source, _)| source.as_str())
            .collect()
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
        // A `std:ref` some document defines becomes a label link; one no
        // document defines is left for a later resolver (or the host).
        if let Node::PendingReference(r) = node
            && is_std_ref(r)
        {
            let Some(id) = self.ref_anchor(&r.target) else {
                return;
            };
            let r = std::mem::take(r);
            *node = Node::Link(Link {
                span: r.span,
                url: format!("#{id}"),
                title: None,
                // An untitled reference shows the anchor's title, unless it
                // brings text of its own (a figure's caption).
                children: r.children,
                target: Some(LinkTarget {
                    label: Some(id),
                    ..LinkTarget::default()
                }),
            });
        }
        // A label names an anchor anywhere in the site.
        if let Node::Link(link) = node
            && let Some(target) = &mut link.target
            && let Some(label) = target.label.clone()
        {
            let found = self.label(&label);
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
        // Without a file list (an older host), only documents are known.
        let checkable = !self.files.is_empty() || self.pages.is_some();
        if check && checkable && !self.exists(&path) {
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
            (Some(fragment), Some(page)) => match page["anchors"].get(fragment) {
                Some(title) => title.as_str(),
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
        // Cross-reference: an empty link takes its target's title.
        if let Node::Link(link) = node
            && link.children.is_empty()
        {
            let title = match &fragment {
                Some(_) => anchor_title,
                None => page.and_then(|p| p["title"].as_str()),
            };
            if let Some(title) = title.filter(|t| !t.is_empty()) {
                link.children.push(text(title));
            }
        }
    }

    /// A `custom:backlinks` node listing the documents that link to
    /// `source`, or `None` if none do.
    fn backlinks(&self, source: &str, heading: &str) -> Option<Node> {
        let items: Vec<Node> = self
            .pages?
            .iter()
            .filter(|(from, page)| {
                let strings = |key: &str| {
                    page[key]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                };
                // Links to the page, or to a label it defines first.
                *from != source
                    && (strings("links").contains(&source)
                        || strings("labels").iter().any(|label| {
                            self.ref_anchor(label)
                                .is_some_and(|id| self.label(&id).first() == Some(&source))
                        }))
            })
            .map(|(from, page)| {
                let title = page["title"].as_str().unwrap_or(from);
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
        testing::run_transform(&plugin, &init, site())
            .await
            .unwrap()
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
        let out = testing::run_transform(&plugin(), &init, vec![a, b])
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
        let mut out = testing::run_transform(&plugin(), &init, vec![a, b])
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
        let mut out = testing::run_transform(&plugin(), &init, vec![a, b])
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
        let mut out = testing::run_transform(&plugin(), &init, vec![a, b])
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
