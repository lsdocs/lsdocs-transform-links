# lsdocs-transform-links

Part of [lsdocs](https://github.com/lsdocs), a documentation processor
built on an LSP-style protocol, whose parsers, transformers and renderers
are plugins.

`crates/transform-links` (`lsdocs-transform-links`, builtin
`transform-links`): checks and resolves links between pages, reporting
broken ones as warnings, and resolves every `pending_reference` against
the `link-targets` collection.

Its settings and behavior are described in the lsdocs documentation
(https://lsdocs.github.io, "transform-links").

## The `link-targets` collection

Every plugin that provides link targets writes them to the collection
`link-targets`, which this plugin defines and reads (Rust:
`lsdocs_transform_links::{LINK_TARGETS, LinkTargetEntry}`). Each entry is
a record:

| Field | Shape | Meaning |
|---|---|---|
| `domain` | `string` | `py`, `cpp`, ..., or `std` for labels, terms and documents. |
| `kind` | `string` | The object type: `function`, `class`, `label`, `doc`, ... |
| `name` | `string` | The name references use (`os.path.join`, a label). |
| `target` | `target` | A document and anchor of this site, or an external `url`. |
| `title` | optional `inline` | What an untitled reference shows. |
| `priority` | optional `integer` | Lower wins among matches (missing is `0`). |

Its `collect` hook writes one `std:label` entry per anchor (named by its
id; titled by its heading or display name; `priority` 1, so that a label
of that name wins) and one entry per
`object_target` (its own domain, kind and name).

Its `resolve` hook turns a `pending_reference` (domain, role, target,
scope) into a link to the entry it names:

- the role's entries in the `link-roles` collection say which kinds it
  takes and which domains it searches, in order: the plugins that declare
  a domain's roles write them (apidoc's language plugins; ext-ref,
  Sphinx's tables for the domains its inventories hold; sphinx-addons,
  `rst`), and entries for one role are united. `cpp:func` searches `cpp`,
  then `c`; `js:func` searches `ts`, then `js`. This plugin adds `std`'s
  `ref`, `numref` (`label`), `keyword` and `option`;
- a role no entry declares takes the kind of its own name, in its own
  domain; `std:any` takes every kind of every domain;
- the name is the target in each enclosing scope, innermost first, then
  the bare target (`std` labels and terms compare lower-cased, spaces
  collapsed).

In each domain in turn, for each name in turn, local entries win over external ones (those with
`target.url`; setting `prefer = "external"` turns this round), then the
lowest `priority`, then collection order. An untitled reference (no
children) shows the entry's title; without one, a local link gets its
anchor's title, or else its id, from `apply` and an external one shows the target. A
reference nothing names is left for the host to report.

## The executable

lsdocs has the plugin built in. The `lsdocs-transform-links` executable is the same
plugin on its own, for a version other than the one built into lsdocs:
install it with `cargo binstall lsdocs-transform-links`, `pip install lsdocs-transform-links` or
`npm install -g @lsdocs/transform-links`, then use it in place of the
built-in with

```toml
[[plugins]]
name = "transform-links"
command = ["lsdocs-transform-links", "run-plugin"]
```

It has no commands of its own; `--version` prints the plugin's version
and protocol version.

## Known limitations

- The `backlinks` hook is sent every document (any page can be linked
  to) and answers with the whole document, even with `backlinks = false`:
  hook declarations cannot depend on settings.
- `collect` reads the text inside headings (for titles) but declares only
  `heading`, as transform-toc does: a hook of another plugin that only
  rewrites inline nodes (`text` and others) in stage `edit` is not
  ordered against it.
- The collections `links-pages`, `links-titles` and `links-index` are
  global to the project, so two configured instances of the plugin both
  write them.
- `resolve` declares the links it writes and their text: a title with
  other inline kinds (`inline_code`, ...) is not ordered against hooks
  that read those kinds.

## TODO

- [ ] Nothing open.
