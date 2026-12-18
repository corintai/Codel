# Codel documentation

| Goal | Start here |
|---|---|
| Decide when to use a declarative policy and which inputs the host should supply | [Why use a declarative decision language?](architecture.md#why-use-a-declarative-decision-language) |
| Follow a decision through a policy | [Getting started](getting-started.md) |
| Write a batch review policy and add a pricing tier | [Developer tutorial](guides/policy-authoring.md) |
| Use an agent for the Codel language, SDK or CLI | [Codel Toolkit skill](../skills/codel-toolkit/SKILL.md) |
| Decide what the policy and its host should verify | [Domain modeling](domain-modeling.md) |
| Configure Action delivery and recover a pending decision | [Action design](domains/actions/design.md) |
| Reuse compiled policies across agent shell calls | [Local CLI daemon](architecture.md#local-cli-daemon) |
| Understand how the SDK, CLI, compiler and engine fit together | [Architecture](architecture.md) |
| Generate a policy from an input schema and a Resource Catalog | [Authoring steps](guides/policy-authoring.md#generate-from-a-resource-catalog) · [Contract rules](../spec/0.1/contracts.md) |
| Supply Resource Bindings from a runtime home or a database and publish a Resource Catalog | [Resource Bindings](architecture.md#resource-bindings) · [Resource Catalog](architecture.md#resource-catalog) · [Working example](examples.md#one-policy-with-file-and-database-bindings) |
| Implement and verify offline backtesting | [Backtesting design](domains/backtesting/design.md) · [Acceptance criteria](domains/backtesting/design.md#acceptance-criteria) |
| Review the alternatives behind the backtesting design | [Architect and Reviewer proposals (中文)](domains/backtesting/implementation-options.md) |
| Compare five backtesting designs and their trade-offs | [Design comparison (中文)](domains/backtesting/comparison.md) |
| Find the definition of a field or expression | [Language specification](../spec/README.md) |
| Trace a payment from evidence collection to a fraud decision | [Payment walkthrough](guides/payment.md) |
| Compare policies and expected outcomes | [Scenario catalog](examples.md) |
| Prepare, publish or resume a release | [Release runbook](runbooks/releasing.md) |
| Locate an implementation package | [Package index](../packages/README.md) |

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-18 | Link the Resource Bindings definition and its relationship to the Resource Catalog. |
| 2026-12-18 | Index Resource Catalog generation and policy authoring. |
| 2026-12-18 | Index policy generation from required external contracts. |
| 2026-12-17 | Link the payment walkthrough. |
| 2026-12-17 | Index runtime configuration and catalog generation. |
| 2026-12-17 | Link the rationale for declarative policies and host-supplied facts. |
| 2026-12-17 | Link the final backtesting design and phased acceptance criteria. |
| 2026-12-17 | Compare two SDK backtesting designs and their acceptance cases. |
| 2026-12-17 | Document typed Actions and reliable dispatch. |
| 2026-12-16 | Index the five backtesting alternatives and their comparison. |
| 2026-12-16 | Link the offline backtesting proposal. |
| 2026-12-15 | Link the release runbook. |
| 2026-12-14 | Link the Codel Toolkit skill for language, SDK and CLI tasks. |
| 2026-12-14 | Separate the developer tutorial and agent skill. |
| 2026-12-14 | Link the policy authoring guide. |
| 2026-12-14 | Organize the guides, language reference, examples and package index. |
