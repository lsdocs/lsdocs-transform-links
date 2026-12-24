# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0](https://github.com/lsdocs/lsdocs-transform-links/compare/lsdocs-transform-links/v0.1.0...lsdocs-transform-links/v0.2.0) - 2026-12-24

### Added

- know the files other plugins add to the output ([#33](https://github.com/lsdocs/lsdocs-transform-links/pull/33))
- [**breaking**] resolve roles from link-roles; drop the Sphinx table ([#28](https://github.com/lsdocs/lsdocs-transform-links/pull/28))
- the lsdocs-transform-links executable ([#25](https://github.com/lsdocs/lsdocs-transform-links/pull/25))
- [**breaking**] protocol 1.0-rc.5 priorities ([#24](https://github.com/lsdocs/lsdocs-transform-links/pull/24))
- [**breaking**] new stage names ([#23](https://github.com/lsdocs/lsdocs-transform-links/pull/23))
- [**breaking**] resolve pending std:ref references; ObjectTargets are anchors ([#13](https://github.com/lsdocs/lsdocs-transform-links/pull/13))
- *(transform-links)* [**breaking**] protocol 1.0-rc.1, file list from the project ([#10](https://github.com/lsdocs/lsdocs-transform-links/pull/10))

### Fixed

- labels win over other ids, and an untitled anchor shows its id ([#32](https://github.com/lsdocs/lsdocs-transform-links/pull/32))
- a role entry taking any kind keeps the union open ([#29](https://github.com/lsdocs/lsdocs-transform-links/pull/29))
- a README for the PyPI package ([#27](https://github.com/lsdocs/lsdocs-transform-links/pull/27))
- std:ref finds labels by name ([#14](https://github.com/lsdocs/lsdocs-transform-links/pull/14))

### Other

- bump lsdocs-plugin-sdk (protocol 0.10.0) ([#34](https://github.com/lsdocs/lsdocs-transform-links/pull/34))
- bump lsdocs-plugin-sdk (protocol 0.9.0) ([#31](https://github.com/lsdocs/lsdocs-transform-links/pull/31))
- [**breaking**] collections and typed syntax items ([#22](https://github.com/lsdocs/lsdocs-transform-links/pull/22))
- declare hooks ([#17](https://github.com/lsdocs/lsdocs-transform-links/pull/17))

## [0.1.0](https://github.com/lsdocs/lsdocs-transform-links/releases/tag/lsdocs-transform-links/v0.1.0) - 2026-11-22

### Added

- release automation ([#3](https://github.com/lsdocs/lsdocs-transform-links/pull/3))
- *(host)* plugin settings in .config/ (Phase 13)
- *(host)* result dependencies and site/parse (Phase 12a)
- content-hash build cache (Phase 7b)
- adopt the shared document shape in plugins (Phase 6d-3 to 6d-5)
- *(host)* normalize parsed documents (Phase 6d-2)
- add site navigation and a sitemap (Phase 6b)
- check links, fill cross-references and add backlinks (Phase 6a)

### Fixed

- settings of the wrong kind are errors; stale options wording
- *(transform-links)* count label links as backlinks

### Other

- *(protocol)* rename pipeline methods (Phase 13)
- deny unwrap, expect and panic outside tests
