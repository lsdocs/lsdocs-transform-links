//! The `link-targets` collection, and resolving `pending_reference` nodes
//! against it.

use std::collections::HashMap;

use lsdocs_plugin_sdk::doctree::{Document, Link, Node, PendingReference, text};
use lsdocs_plugin_sdk::hooks::{Collection, DocumentOutput, EntryOf, Rewrite, RewriteDocument};
use lsdocs_plugin_sdk::shape::{Inline, Target};
use lsdocs_plugin_sdk::{Context, PluginError, PluginResult, Shape, relative_path};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The collection of link targets: every object, label or page a
/// reference may name. This plugin writes the anchors and object targets
/// of the site (`collect`) and resolves `pending_reference` nodes against
/// all of it (`resolve`); other plugins add their own (an inventory
/// plugin, external ones with `target.url`).
pub const LINK_TARGETS: Collection<LinkTargetEntry> = Collection::new("link-targets");

/// One entry of the [`LINK_TARGETS`] collection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Shape)]
pub struct LinkTargetEntry {
    /// The domain: `py`, `cpp`, ..., or `std` for labels, terms and
    /// documents.
    pub domain: String,
    /// The object type within the domain: `function`, `class`, `label`,
    /// ... A reference's role takes certain kinds (`py:meth` takes
    /// `method`, `classmethod` and `staticmethod`, `std:ref` takes
    /// `label`); a role this plugin does not know takes the kind of its
    /// own name.
    pub kind: String,
    /// The name references use: a qualified name (`os.path.join`), a
    /// label. `std` labels and terms compare lower-cased, their spaces
    /// collapsed.
    pub name: String,
    /// Where it is: a document and anchor of this site, or an external
    /// URL (`url`).
    pub target: Target,
    /// What an untitled reference to it shows.
    pub title: Option<Inline>,
    /// Among matches of one locality, the lowest number wins (missing is
    /// `0`); then the first in collection order.
    pub priority: Option<i64>,
}

impl LinkTargetEntry {
    /// Whether the target is on another site.
    fn external(&self) -> bool {
        self.target.0.url.is_some()
    }
}

/// `(domain, role, kinds)`: the kinds a role takes, from Sphinx's domains.
const TABLE: &[(&str, &str, &[&str])] = &[
    // Python
    ("py", "func", &["function"]),
    ("py", "meth", &["method", "classmethod", "staticmethod"]),
    ("py", "class", &["class", "exception"]),
    ("py", "exc", &["exception", "class"]),
    ("py", "attr", &["attribute", "property", "method"]),
    ("py", "data", &["data"]),
    ("py", "const", &["data", "attribute"]),
    ("py", "mod", &["module"]),
    ("py", "type", &["type"]),
    (
        "py",
        "obj",
        &[
            "function",
            "data",
            "class",
            "exception",
            "method",
            "classmethod",
            "staticmethod",
            "attribute",
            "property",
            "module",
            "type",
        ],
    ),
    // C
    ("c", "func", &["function"]),
    ("c", "member", &["member", "var", "functionParam"]),
    ("c", "var", &["member", "var", "functionParam"]),
    ("c", "struct", &["struct"]),
    ("c", "type", &["type", "struct", "union", "enum"]),
    // C++ (structs are stored as classes)
    ("cpp", "func", &["function"]),
    ("cpp", "var", &["member"]),
    ("cpp", "struct", &["class"]),
    ("cpp", "enum", &["enum", "enum-struct", "enum-class"]),
    (
        "cpp",
        "type",
        &[
            "type",
            "class",
            "union",
            "function",
            "enum",
            "enum-struct",
            "enum-class",
        ],
    ),
    // JavaScript
    ("js", "func", &["function", "class"]),
    ("js", "meth", &["method"]),
    ("js", "attr", &["attribute"]),
    ("js", "mod", &["module"]),
    // reStructuredText
    ("rst", "dir", &["directive", "directive:option"]),
    // Standard
    ("std", "ref", &["label"]),
    ("std", "numref", &["label"]),
    ("std", "keyword", &["keyword", "label"]),
    ("std", "option", &["cmdoption", "option"]),
];

/// Whether `role` of `domain` takes entries of `kind`. The role `any`
/// takes every kind of every domain.
fn takes(domain: &str, role: &str, entry: &LinkTargetEntry) -> bool {
    if role == "any" {
        return true;
    }
    if entry.domain != domain {
        return false;
    }
    match TABLE.iter().find(|(d, r, _)| *d == domain && *r == role) {
        Some((_, _, kinds)) => kinds.contains(&entry.kind.as_str()),
        None => entry.kind == role,
    }
}

/// Labels and terms compare lower-cased, their spaces collapsed.
fn folded(domain: &str, kind: &str) -> bool {
    domain == "std" && matches!(kind, "label" | "term")
}

/// A name as an index key: folded for labels and terms.
fn key(domain: &str, kind: &str, name: &str) -> String {
    if folded(domain, kind) {
        crate::label_name(name)
    } else {
        name.to_owned()
    }
}

/// The names `r` may mean: its target in each enclosing scope, innermost
/// first, then the bare target.
fn candidates(r: &PendingReference) -> Vec<String> {
    let sep = match r.domain.as_str() {
        "c" | "cpp" | "rs" => "::",
        _ => ".",
    };
    let mut names: Vec<String> = Vec::new();
    for i in (0..=r.scope.len()).rev() {
        let mut parts: Vec<&str> = r.scope[..i].iter().map(String::as_str).collect();
        parts.push(&r.target);
        let name = parts.join(sep);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// The link targets, indexed by name.
struct Targets<'a> {
    by_key: HashMap<String, Vec<(usize, &'a LinkTargetEntry)>>,
    external_first: bool,
}

impl<'a> Targets<'a> {
    fn new(entries: &'a [EntryOf<LinkTargetEntry>], external_first: bool) -> Self {
        let mut by_key: HashMap<String, Vec<(usize, &LinkTargetEntry)>> = HashMap::new();
        for (i, e) in entries.iter().enumerate() {
            let e = &e.value;
            by_key
                .entry(key(&e.domain, &e.kind, &e.name))
                .or_default()
                .push((i, e));
        }
        Self {
            by_key,
            external_first,
        }
    }

    /// The entry `r` names: for each candidate name in turn, local
    /// entries before external ones (or the other way round), then the
    /// lowest priority, then the first in collection order.
    fn find(&self, r: &PendingReference) -> Option<&'a LinkTargetEntry> {
        for name in candidates(r) {
            let folded_key = crate::label_name(&name);
            let keys: &[&str] = if folded_key == name {
                &[name.as_str()]
            } else {
                &[name.as_str(), folded_key.as_str()]
            };
            let best = keys
                .iter()
                .filter_map(|k| self.by_key.get(*k))
                .flatten()
                .filter(|(_, e)| {
                    takes(&r.domain, &r.role, e) && key(&e.domain, &e.kind, &name) == e_key(e)
                })
                .min_by_key(|(i, e)| {
                    (
                        e.external() != self.external_first,
                        e.priority.unwrap_or(0),
                        *i,
                    )
                });
            if let Some((_, e)) = best {
                return Some(e);
            }
        }
        None
    }
}

/// An entry's own index key.
fn e_key(e: &LinkTargetEntry) -> String {
    key(&e.domain, &e.kind, &e.name)
}

/// Resolves the `pending_reference` nodes of each document against the
/// `link-targets` collection. One nothing names is left alone; the host
/// reports what is left.
#[derive(Debug, Clone, Copy, Default)]
pub struct Resolve;

impl RewriteDocument for Resolve {
    async fn run(
        &self,
        document: &mut Document,
        _out: &mut DocumentOutput<Rewrite>,
        ctx: &Context,
    ) -> PluginResult<()> {
        let external_first = match ctx.settings().get("prefer") {
            None | Some(Value::Null) => false,
            Some(Value::String(s)) if s == "local" => false,
            Some(Value::String(s)) if s == "external" => true,
            Some(other) => {
                return Err(PluginError::new(format!(
                    "`prefer` must be \"local\" or \"external\", not {other}"
                )));
            }
        };
        let entries = ctx.entries(&LINK_TARGETS)?;
        let targets = Targets::new(&entries, external_first);
        let source = document.source.clone();
        rewrite(&mut document.children, &targets, &source);
        Ok(())
    }
}

fn rewrite(nodes: &mut [Node], targets: &Targets<'_>, source: &str) {
    for node in nodes.iter_mut() {
        if let Node::PendingReference(r) = node
            && let Some(entry) = targets.find(r)
        {
            *node = link(std::mem::take(r), entry, source);
            continue;
        }
        if let Some(children) = node.children_mut() {
            rewrite(children, targets, source);
        }
    }
}

/// The link `r` becomes. An untitled reference (one without children)
/// shows the entry's title; without one, a local link is left empty (the
/// `apply` hook fills it with its target's title) and an external one
/// shows the reference's target.
fn link(r: PendingReference, entry: &LinkTargetEntry, source: &str) -> Node {
    let target = entry.target.0.clone();
    let url = match (&target.url, &target.document, &target.anchor) {
        (Some(url), _, _) => url.clone(),
        (None, _, Some(anchor)) => format!("#{anchor}"),
        (None, Some(document), None) => relative_path(source, document),
        (None, None, None) => String::new(),
    };
    let mut children = r.children;
    if children.is_empty() {
        match &entry.title {
            Some(title) if !title.0.is_empty() => children = title.0.clone(),
            _ if entry.external() => children = vec![text(&r.target)],
            _ => {}
        }
    }
    Node::Link(Link {
        span: r.span,
        url,
        title: None,
        children,
        target: Some(target),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use lsdocs_plugin_sdk::doctree::{LinkTarget, plain_text};

    fn entry(
        domain: &str,
        kind: &str,
        name: &str,
        url: Option<&str>,
        priority: Option<i64>,
    ) -> EntryOf<LinkTargetEntry> {
        let target = match url {
            Some(url) => LinkTarget {
                url: Some(url.into()),
                ..LinkTarget::default()
            },
            None => LinkTarget {
                document: Some("api.md".into()),
                anchor: Some(name.into()),
                ..LinkTarget::default()
            },
        };
        EntryOf {
            from: "test".into(),
            source: None,
            value: LinkTargetEntry {
                domain: domain.into(),
                kind: kind.into(),
                name: name.into(),
                target: Target(target),
                title: None,
                priority,
            },
        }
    }

    fn reference(domain: &str, role: &str, target: &str, scope: &[&str]) -> PendingReference {
        PendingReference {
            domain: domain.into(),
            role: role.into(),
            target: target.into(),
            scope: scope.iter().map(|s| (*s).to_owned()).collect(),
            ..PendingReference::default()
        }
    }

    /// Where `r` resolves to: the URL or `document#anchor`.
    fn found(
        entries: &[EntryOf<LinkTargetEntry>],
        external_first: bool,
        r: &PendingReference,
    ) -> Option<String> {
        let targets = Targets::new(entries, external_first);
        targets.find(r).map(|e| {
            let t = &e.target.0;
            t.url.clone().unwrap_or_else(|| {
                format!(
                    "{}#{}",
                    t.document.clone().unwrap_or_default(),
                    t.anchor.clone().unwrap_or_default()
                )
            })
        })
    }

    #[test]
    fn local_before_external_then_priority() {
        let entries = vec![
            entry("py", "function", "f", Some("https://a/f"), Some(2)),
            entry("py", "function", "f", Some("https://b/f"), Some(1)),
            entry("py", "function", "f", None, None),
        ];
        let r = reference("py", "func", "f", &[]);
        assert_eq!(found(&entries, false, &r).as_deref(), Some("api.md#f"));
        assert_eq!(found(&entries, true, &r).as_deref(), Some("https://b/f"));
        assert_eq!(
            found(&entries[..2], false, &r).as_deref(),
            Some("https://b/f")
        );
    }

    #[test]
    fn roles_take_kinds_and_scopes_are_tried_innermost_first() {
        let entries = vec![
            entry("py", "method", "C.m", None, None),
            entry("py", "function", "m", None, None),
            entry("py", "class", "E", None, None),
            entry("std", "label", "My Label", None, None),
            entry("c", "macro", "M", None, None),
        ];
        let at = |r: PendingReference| found(&entries, false, &r);
        assert_eq!(
            at(reference("py", "meth", "m", &["C"])).as_deref(),
            Some("api.md#C.m")
        );
        assert_eq!(
            at(reference("py", "func", "m", &["C"])).as_deref(),
            Some("api.md#m")
        );
        assert_eq!(
            at(reference("py", "exc", "E", &[])).as_deref(),
            Some("api.md#E")
        );
        assert_eq!(at(reference("py", "func", "E", &[])), None);
        assert_eq!(
            at(reference("std", "ref", "my  label", &[])).as_deref(),
            Some("api.md#My Label")
        );
        // A role the table does not know takes the kind of its name.
        assert_eq!(
            at(reference("c", "macro", "M", &[])).as_deref(),
            Some("api.md#M")
        );
        assert_eq!(at(reference("js", "func", "m", &[])), None);
    }

    #[test]
    fn untitled_references_show_the_title_or_the_target() {
        let mut titled = entry("py", "function", "f", Some("https://a/f"), None).value;
        titled.title = Some(Inline(vec![text("f()")]));
        let untitled = entry("py", "function", "f", Some("https://a/f"), None).value;
        let local = entry("py", "function", "f", None, None).value;
        let r = reference("py", "func", "f", &[]);
        let shown = |e: &LinkTargetEntry, r: PendingReference| match link(r, e, "index.md") {
            Node::Link(l) => format!("{} {}", l.url, plain_text(&l.children)),
            n => panic!("{n:?}"),
        };
        assert_eq!(shown(&titled, r.clone()), "https://a/f f()");
        assert_eq!(shown(&untitled, r.clone()), "https://a/f f");
        assert_eq!(shown(&local, r.clone()), "#f ");
        let mut own = r;
        own.children = vec![text("mine")];
        assert_eq!(shown(&titled, own), "https://a/f mine");
    }
}
