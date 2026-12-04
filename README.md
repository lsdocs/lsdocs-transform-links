# lsdocs-transform-links

Part of [lsdocs](https://github.com/lsdocs), a documentation processor
built on an LSP-style protocol, whose parsers, transformers and renderers
are plugins.

`crates/transform-links` (`lsdocs-transform-links`, builtin
`transform-links`): checks and resolves links between pages, reporting
broken ones as warnings.

Its settings and behavior are described in the lsdocs documentation
(https://lsdocs.github.io, "transform-links").

## Known limitations

- The `backlinks` hook is sent every document (any page can be linked
  to) and answers with the whole document, even with `backlinks = false`:
  hook declarations cannot depend on settings.
- `collect` reads the text inside headings (for titles) but declares only
  `heading`, as transform-toc does: a hook of another plugin that only
  rewrites inline nodes (`text` and others) in stage `resolve` is not
  ordered against it.
- The exports `links-pages`, `links-titles` and `links-index` are global
  to the project, so two configured instances of the plugin clash at
  startup.

## TODO

- [ ] Nothing open.
