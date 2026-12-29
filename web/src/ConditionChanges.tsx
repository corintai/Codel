import { conditionDiff, operators, useStatus } from "./analysis"
import { Expression, Scope, Source } from "./links"
import { useLabels, type Execution } from "./model"
import { JsonValue } from "./components/JsonView"

export function ConditionChanges({ before, after }: { before: Execution; after: Execution }) {
  const { t } = useLabels()
  const status = useStatus()
  const changes = conditionDiff(before, after)
  const tree = after.profile.pipeline
  const row = tree?.decision?.row
  return <>
    <h3>{t("Changed conditions", "发生变化的条件")} <small>{changes.length}</small></h3>
    {row != null && <p>{t("Current match", "当前命中")} · <Source to={`row.pipeline.${tree?.id}.${row}`}>
      {tree?.id} / Decision #{row + 1}</Source></p>}
    {changes.map(({ condition, from, to, previous, current }) => <div className="check-row" key={condition.key}>
      <div className="check-header"><small><Scope path={condition.path}/></small>
        <span>{status(from)} → <b data-state={to}>{status(to)}</b></span></div>
      <Expression text={condition.source ?? ""} pipeline={condition.path[0] ?? ""}/>
      {[previous, current].map((item, i) => item?.operator && <div key={i}>
        <small>{i ? t("After", "调整后") : t("Before", "调整前")} · </small>
        <code><JsonValue value={item.left}/> {operators[item.operator] ?? item.operator} <JsonValue value={item.right}/> → {status(i ? to : from)}</code>
      </div>)}
    </div>)}
  </>
}
