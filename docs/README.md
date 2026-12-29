# Codel documentation

[Interactive quickstart](guides/quickstart.md) · [First decision](getting-started.md) · [CLI](cli/README.md) · [SDKs](sdk/README.md) · [Language specification](../spec/README.md) · [Chinese README](guides/quickstart-zh.md)

## Write a policy

- [Model a business decision](domain-modeling.md) and [write a policy](guides/policy-authoring.md).
- [Check available resources](runtime/catalog.md) and [generate from a Catalog](guides/policy-authoring.md#generate-from-a-resource-catalog).
- [Trace a payment](guides/payment.md) or [explore the four example domains](examples.md).
- Use the [Codel Toolkit](../skills/codel-toolkit/SKILL.md) and [agent reading index](AGENT_READING_INDEX.md).

## Run and compare

- [Try Codel Playground](guides/quickstart.md#codel-playground) with local example policies or [replay an exported project](guides/playground-export.md).
- [Use policy plugins](cli/plugins.md) or [develop a plugin with the Drools example](guides/plugin-development.md).
- [Install the CLI](cli/README.md#installation), [reuse the daemon](cli/README.md#reuse-a-policy-across-shell-calls) or [embed an SDK](sdk/README.md).
- [Bind providers](runtime/resources.md), [choose a connector](runtime/connectors.md) and [inspect or export a Catalog](runtime/catalog.md).
- [Deliver Actions and recover pending requests](domains/actions/design.md).
- [Backtest policies](cli/backtesting.md) · [中文回测示例](cli/backtesting-zh.md) · [Interpret the results](domains/backtesting/design.md#result-files).

## Maintain Codel

- [Playground CLI integration proposal (中文)](playground-plan-zh.md) covers installation, project loading and offline execution.
- [Agent tooling plan](agent-plan.md) · [CLI contracts](cli/agent-tools.md) · [Agent benchmark](runbooks/agent-benchmark.md)
- [Architecture](architecture.md) · [Rust packages](packages/README.md) · [Trace and replay](sdk/engine.md) · [Backtest design](domains/backtesting/design.md)
- [Tests and benchmarks](runbooks/testing.md) · [Semantic coverage](runbooks/semantic-coverage.md)
- [Release procedure](runbooks/releasing.md) · [Package READMEs](runbooks/releasing.md#package-readmes)

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-27 | Index the Playground CLI integration proposal. |
| 2026-12-26 | Index the Codel Playground offline replay guide. |
| 2026-12-25 | Link the local web simulator guide. |
| 2026-12-23 | Add the plugin usage and development guides. |
| 2026-12-22 | Link the Chinese version of the project README. |
| 2026-12-21 | Index the Rust packages and release README sources. |
| 2026-12-20 | Link language rules to their regression tests. |
| 2026-12-19 | Organize documentation by task. |
| 2026-12-18 | Link the resource configuration definition and its relationship to the Resource Catalog. |
| 2026-12-18 | Index Resource Catalog generation and policy authoring. |
| 2026-12-18 | Index policy generation from required external contracts. |
| 2026-12-17 | Link the payment walkthrough. |
| 2026-12-17 | Index runtime configuration and catalog generation. |
| 2026-12-17 | Link the rationale for declarative policies and host-supplied facts. |
| 2026-12-17 | Link the final backtesting design and phased acceptance criteria. |
| 2026-12-17 | Document typed Actions and reliable dispatch. |
| 2026-12-15 | Link the release runbook. |
| 2026-12-14 | Link the Codel Toolkit skill for language, SDK and CLI tasks. |
| 2026-12-14 | Separate the developer tutorial and agent skill. |
| 2026-12-14 | Link the policy authoring guide. |
| 2026-12-14 | Organize the guides, language reference, examples and package index. |
