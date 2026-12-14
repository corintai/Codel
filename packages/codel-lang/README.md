# Codel language frontend

**Status** · [Workspace scaffold](../README.md). Implementation pending.

The frontend will parse policy documents and expressions into a shared
syntax tree. It will define the types used by the compiler and engine.
Keep source locations for diagnostics and check syntax that disappears
during YAML decoding, including [scalar spelling and duplicate keys](../../spec/0.2/overall.md#yaml-source).
