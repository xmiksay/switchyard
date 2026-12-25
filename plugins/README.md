# Built-in plugins

Each `<name>/plugin.yaml` here is a switchyard plugin, embedded into the binary at build time
(`src/plugin/catalog.rs`). The format, the install flow and what each plugin ships are in
[`docs/plugins.md`](../docs/plugins.md). Every manifest is validated by `make test`
(`plugin::catalog` tests): a plugin that does not validate fails the build gate.
