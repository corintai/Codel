# Codel repository guidance

## Keep both README versions in sync

Whenever you change the root `README.md`, update its Simplified Chinese
counterpart `docs/guides/quickstart-zh.md` in the same change. Match the
features, examples, commands and links, adjusting relative paths and anchors.

## Where to document a change

Keep `spec/` exclusively for the Codel language itself. Write for agents
that generate and validate policies. Include syntax, schemas, types, scope,
evaluation rules, errors, versioning and examples that clarify those rules.

Put all other documentation in the relevant file under `docs/`. Use the
[documentation index](docs/README.md) to find the existing topic. For example,
resource design rationale and criteria for adding new kinds belong in
[architecture](docs/architecture.md). Advice on choosing a resource belongs
in the [policy authoring guide](docs/guides/policy-authoring.md).

When a topic spans both directories, define the language rule once in
`spec/` and link to it from the explanation in `docs/`. For example,
document when State writes commit in `spec/` and why a policy might use
State instead of a Feature in `docs/`.

## Keep the specification self-contained

References across the `spec/` boundary go one way. Other files, including
those in `docs/`, `examples/` and `tests/`, may refer to `spec/`. Files in
`spec/` may refer only to files within `spec/`. This applies to optional
reading, plain-text paths, links, images, includes and JSON Schema `$ref`
targets. The standard `$schema` URI identifies the JSON Schema dialect.

Inline the smallest example that explains a rule. Reuse an existing
example through a relative link within `spec/`. When illustrating Codel
imports, show the relevant contents of the example files within `spec/`.

After editing, check a copy of `spec/` in an otherwise empty directory.
All links, anchors and schema references must resolve offline, and an
agent must be able to understand the rules and examples from that copy.
