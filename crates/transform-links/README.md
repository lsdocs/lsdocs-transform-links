# lsdocs-transform-links

First-party link checking, cross-reference and backlinks plugin. A plugin of [lsdocs](https://lsdocs.github.io), the documentation processor: what it does and its settings are in [Built-in plugins](https://lsdocs.github.io/plugins/#transform-links).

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

Source: https://github.com/lsdocs/lsdocs-transform-links. License: Apache-2.0 OR MIT.
