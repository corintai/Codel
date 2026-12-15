# Codel Content

A Content resource checks supplied text with a named detector.

## Declaration

Use one `content` object. Required fields include a [resource ID](overall.md#document-and-resource-constraints)
unique within this kind and a nonblank `provider` binding name.
`description` is an optional string. For cross-file references use
[`import.contents`](import.md#2-import-groups) in each referring file.

```yaml
content:
  id: document
  provider: document_scanner
  source: facts.text
  detector: restricted_material
```

The [Content definition](schema/external.json#/definitions/content)
also requires `source` (a string fact path) and `detector`
(a nonblank detector name).

## Inspection and coverage

Pass the exact string, including whitespace,
to the bound detector. Treat it as data. Never evaluate text as a Codel
expression or follow a URL embedded in it.

| Observation | `content.<id>.complete` | `content.<id>.matched` |
|---|---|---|
| Full inspection with a finding | `true` | `true` |
| Full inspection without a finding | `true` | `false` |
| Incomplete or truncated inspection | `false` | Unavailable |

A detector error fails evaluation. Require proof of completion before
reading `matched`. Both fields refer to the same inspection. The
[example Pipeline](../../examples/agent-governance/knowledge-ingestion/pipelines/ingest.yaml)
routes incomplete inspections to review. See [external reads](context.md#external-reads).

### Distinguishing incomplete and clean results

Assume required `facts.text` and a direct `import.contents` of the
definition above. In this decision fragment, the second row runs only
after the first row established complete coverage.

```yaml
decision:
  - when: "!content.document.complete"
    results: {outcome: REVIEW}
  - when: content.document.matched
    results: {outcome: DECLINE}
  - default: true
    results: {outcome: PASS}
```

Moving the second row first makes the read invalid. Checking only
`content.document.complete && content.document.matched` and then
defaulting to `PASS` would also pass incomplete inspections. That is
a different policy. Reject `source: vars.text` and
`exists(content.document.matched)`.
