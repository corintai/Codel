# Codel Playground

## Audience

Use this guide if you downloaded a run from Codel Playground.

## Feature overview

Replay the saved decision offline or change the facts to try another case.

## CLI downloads

In `codel playground`, run a request and open **Compare**. **Replay project**
includes the policy as evaluated, original request text, an ordered record
and a replay command. Run `sh replay.sh` after extracting the ZIP. The CLI
checks replay before download. When the run used resource contracts, the package stores their public
definitions in `scenario.json`. Keep that file beside `record.json` and
the `policy/` directory. The CLI checks the policy and contract revisions
during replay. The package omits provider settings and credentials.
A workspace created with `codel playground --export-examples DIR` stores
public contracts in `test/<id>/cases.json` under `resource_contracts`.
The explorer renders `cases.json#resource_contracts` as read-only YAML.
Use `codel repo validate DIR` to check the export. For live providers,
supply a separate trusted `resources.yaml` with `--resources`.

Use the SDK examples below only when their files are included.

**Regression test** and **Strict test** add a verification suite and fixture
when the replies can be reproduced by that fixture. Follow the command in
the ZIP README. If repeated calls require different replies, use ordered
replay. A downloaded patch can be checked with `codel patch --offline
--dry-run --policy demo codel-patch.json`. The patch applies to the original
revision and includes the contents of changed files. Protect all downloads.

## Steps

Run these commands in the extracted folder. Choose one runtime that matches
the version in `version.txt`. The examples use recorded provider responses,
so they need no Docker, server, credentials or network during replay.

| Runtime | Install once | Replay |
| --- | --- | --- |
| CLI | [Install with curl](#cli) | `sh replay.sh` |
| Python | `python3 -m pip install corint-codel` | `python3 replay.py` |
| TypeScript | `npm install @corint/codel tsx` | `npx tsx replay.ts` |

## CLI

On macOS or Linux (glibc), run these commands in Bash from the extracted
folder to install the published CLI release recorded in `version.txt`.
For an unpublished development build, use the executable that started
Playground instead. The ZIP contains inputs, internal reasons and recorded
resource responses. Treat it as private data.

```sh
curl -fsSL https://corint.ai/codel/install | bash -s -- --version "$(cut -d ' ' -f 2 version.txt)"
export PATH="$HOME/.corint/bin:$PATH"
codel --version
```

## Inputs and outputs

Compare the result with `expected.json`. Replay uses the original request
in `record.json` and checks the policy revision. It never dispatches actions.
Treat this archive as private if you entered sensitive values.

To explore the decision, open the pipeline named in `scenario.json`.
Change a value in `facts.json` and evaluate it with the saved responses.

```sh
codel explain --offline --no-daemon --policy policy --as-of "$(cat as-of.txt)" --facts "$PWD/facts.json" --fixture "$PWD/observations.json"
```

## FAQ

**Why did an edited request fail offline?**

A request that needs different observations may fail offline. Run it in
Playground and export a new example to capture those responses.

## 中文说明

在解压后的目录中选择上表中的一种方式运行，版本与 `version.txt` 保持一致。
使用 CLI 时，在 macOS 或 Linux（glibc）上用 Bash 运行上方的 [curl 安装命令](#cli)，
即可自动读取并安装示例对应的正式版本。
回放会自动从 `scenario.json` 加载冻结的公开资源契约，使用 `record.json` 中的原始请求和资源响应，检查策略和资源版本，不连接外部服务，
也不投递动作。可以将结果与 `expected.json` 对比。压缩包含有输入数据，请妥善保管。

根据 `scenario.json` 打开对应的策略文件。修改 `facts.json` 后，可用上面的
`codel explain` 命令重新计算。若新请求需要其他资源响应，请在 Playground
中运行该请求后重新导出。


## Decision Studio

In the Codel workspace, choose **Import** and select the original ZIP.
Studio replays the recorded case offline and asks before replacing your
draft. Run the imported case again after editing the draft. A changed
provider call may require a new recording. Studio keeps its own resource
configuration and ignores the bundled scripts.

在 Decision Studio 的 Codel 工作区选择“导入”，直接选择 ZIP。离线回放
通过并确认后，原草稿会备份。编辑策略后，可点击“离线验证当前草稿”。
如果新策略需要未记录的资源调用，请重新导出。导入不会替换资源配置，
也不会执行压缩包里的脚本。

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-27 | Explain CLI replay, regression tests and patch downloads. |
| 2026-12-26 | Add offline replay steps for exported Playground runs. |
