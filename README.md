# Corint CDL

Language specifications, JSON Schemas and complete examples for Corint Decision Language.

- [Language overview](overall.md)
- [Feature definitions](feature.md)
- [Import and resource resolution](import.md)
- [Authoring schema](schema/authoring.json) and [strict Core schema](schema/core.json)
- [Payment review example](examples/payment-review/guide.md)

## Use with corint-decision

Clone this repository alongside `corint-decision`, then set its `.env` entry:

```dotenv
CORINT_CDL_DIR=../corint-cdl
```

An exported `CORINT_CDL_DIR` takes precedence over `.env`. Relative paths resolve
from the `corint-decision` workspace root. Rust builds embed the selected language
references and schemas; changing this checkout requires rebuilding the consumers.
This path selects language assets, not a deployed policy repository.

See [LICENSE](LICENSE) for the inherited Elastic License 2.0 terms.
