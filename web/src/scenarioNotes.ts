// A reading prompt for each example. The policy drawer is the source of truth for thresholds.
export const scenarioNotes: Record<string, [string, string]> = {
  underwrite: [
    "Read the rows in order. Serious arrears and missing credit data are handled before affordability. At exactly 40% the strict review test is false. At 60% the decline test is already true.",
    "按顺序阅读决策行。严重逾期和信用数据缺失优先处理，再评估还款能力。负债率恰好 40% 时不满足大于 40% 的复核条件，达到 60% 时已满足拒绝条件。"],
  credit: [
    "Follow the score lookup into the offer table. A missing score leaves the offer undecided instead of assigning a low limit.",
    "沿着信用分查询进入额度表。缺失评分时暂缓报价，不会直接给出低额度。"],
  pricing: [
    "Start with the base table and follow the rate variable into the adjustment rules. Separate the effect of the term from the autopay discount.",
    "先看基础定价表，再跟踪利率变量进入调整规则，分别查看期限加价和自动还款折扣的影响。"],
  monitor: [
    "Check which repayments fall inside the observation window. Compare the rows for missing history, isolated delays and repeated delays.",
    "先确认哪些还款记录在观察窗口内，再比较缺失历史、偶发逾期和重复逾期的处理。"],
  bureau_check: [
    "The application ID selects a single report. Compare a high inquiry count with a missing report to see why they need different outcomes.",
    "申请编号用于查询单份征信报告。比较查询次数过多和查无报告的情况，观察为何两者需要不同处理。"],
  credit_admission: [
    "Check the screening step before opening the model call. The guard can skip inference when existing defaults or debt already determine the next step.",
    "先看准入筛查，再看模型调用。违约记录或负债已足以决定下一步时，前置条件可以跳过推理。"],
  credit_limit: [
    "Bureau and payroll reports are independent, so they can run in parallel. Follow their outputs into the pricing table and compare its cap with the requested amount.",
    "征信和工资报告互不依赖，可并行获取。查看定价表如何使用两个结果，再对比额度上限和申请金额。"],
  credit_scoring: [
    "Inspect each scoring rule and its points. The final row uses the accumulated score, so a single match may leave the outcome unchanged.",
    "检查每条评分规则的分值和累计分。最终决策行使用总分，单条规则命中后结果可能保持不变。"],
  exposure_control: [
    "Follow the balance lookup and pending reservations. Include the proposed amount when checking the projected exposure.",
    "跟踪余额查询和待结算预留，判断总风险敞口时还要加上本次申请金额。"],
  overdue_management: [
    "Trace the servicing rules before reading the final row. Compare the evidence needed to continue processing with the evidence that triggers review.",
    "先追踪贷后处置规则，再查看最终决策行。比较继续处理所需的信息与触发复核的证据。"],
  risk_pricing: [
    "Change one dimension at a time. Follow the selected rate back to its decision table to see which grade and term combination matched.",
    "每次只改变一个维度。从选中的利率回到决策表，查看命中的等级和期限组合。"],
  renewal: [
    "Follow the screening pipeline before income verification. Check when referral state is set or cleared and how a repeated referral changes the action.",
    "先看筛查子流程，再看收入核验。检查何时记录或清除复核状态，以及连续转交复核如何改变后续动作。"],
  transfer: [
    "Compare the event time with the time a transfer became visible. Follow the resulting aggregates and recipient evidence into the risk rules.",
    "区分交易发生时间与数据可见时间，查看由此得到的聚合值和收款人信息如何进入风险规则。"],
  application: [
    "Compare the identity check with the graph lookup. A direct identity concern and a shared device with a restricted account provide different evidence.",
    "对比身份核验和关系图查询。直接的身份疑点与共用受限账户设备是两种不同证据。"],
  refund: [
    "First establish the refundable balance. Then check where the funds would go. An amount within the balance can still need review.",
    "先计算可退余额，再检查退款去向。金额在余额之内也可能需要复核。"],
  login: [
    "Use the graph result alongside the login history. Inspect which decision row takes priority when several risk indicators occur together.",
    "结合设备关系和登录历史，查看多个风险信号同时出现时哪一行决策优先。"],
  card_velocity: [
    "The count uses both a time window and a status filter. Check why an approved transaction or an older decline does not increase the count.",
    "计数同时受时间窗口和状态过滤约束。观察已通过交易或较早的拒绝记录为何不会增加计数。"],
  city_payment: [
    "Compare a returned count of zero with a missing lookup. The first is evidence about recent activity, while the second leaves it unknown.",
    "比较计数为零和查不到记录。前者说明近期没有同城成功支付，后者表示情况未知。"],
  account_takeover: [
    "Look for the first conclusive device check. Its position can save a login history read. Inspect skipped expressions to confirm the short circuit.",
    "找到最早可以直接判断的设备检查。它可以省去登录历史查询，在跳过的表达式中检查短路情况。"],
  fraud_ring: [
    "Follow the shared device links, then inspect how the assessment combines the linked accounts with observed devices.",
    "沿共用设备关系查看关联账户，再看评估步骤如何结合已观察到的设备信息。"],
  identity_fraud: [
    "Follow the onboarding rules into the selected outcome. Distinguish evidence that requires more verification from a definitive rejection.",
    "跟踪开户核验规则至最终结果，区分需要补充验证的证据和直接拒绝的依据。"],
  prepare_payment: [
    "Inspect the lookup, explanation and list checks separately. Identify the evidence that will be available to the payment decision.",
    "分别检查查询、解释和名单检查步骤，确认支付决策可以使用哪些证据。"],
  payment: [
    "Follow the blocklist check before provider selection. Inspect which provider supplied the identity evidence used by the final risk check.",
    "从黑名单检查跟踪到提供方选择，确认最终风险检查使用的身份信息来自哪个提供方。"],
  promotion_abuse: [
    "Follow the coupon eligibility rules in order. Inspect which signals call for review and which ones disqualify the request.",
    "依次检查优惠券资格规则，区分需要复核的信号与直接失去资格的条件。"],
  transfer_verification: [
    "The model score controls whether proof is needed. Inspect the guard on the proof step and the action chosen when verification cannot finish.",
    "模型分值决定是否需要验证。检查验证步骤的前置条件，以及验证未完成时选择的动作。"],
  beneficiary_transfer: [
    "The same service checks each party separately. Compare the two responses, then follow the payer's previous anomaly into the escalation decision.",
    "同一服务分别核验双方。对比两次响应，查看付款人的上次异常如何影响本次升级处理。"],
  device_score: [
    "Redis supplies a score by device ID. Compare a device at the threshold with an unknown device. A missing score cannot establish low risk.",
    "Redis 按设备编号提供评分。比较恰好达到阈值的设备与未知设备。缺失评分无法证明风险较低。"],
  refund_velocity: [
    "Compare two accounts with different refund histories. Only requests in the one-hour window count toward review, even when older requests exist.",
    "比较两个账户的退款记录。即使存在更早的退款，也只有一小时内的申请计入复核判断。"],
  export_data: [
    "Check the permission and device results separately. On approval, read the requested actions to see which protections still apply.",
    "分别查看权限和设备检查结果。通过后继续查看动作，确认仍需执行的保护措施。"],
  data_export: [
    "The scan covers the whole payload. Compare the approval roles and their timestamps with the requirements of the selected row.",
    "扫描覆盖完整导出内容。将审批角色和时间戳与命中决策行的要求逐项对照。"],
  data_protection: [
    "Inspect the fields in the support response. Follow the rule that determines whether the response can be released or needs to wait.",
    "检查客服回复中的字段，跟踪判断可以发送还是需要暂缓的规则。"],
  privileged_operation: [
    "Check the scope and lifetime of the requested change together with approval evidence. Inspect why a temporary grant may still be denied.",
    "将临时变更的权限范围和有效期与审批证据对照，查看临时授权仍可能被拒绝的原因。"],
  resource_access: [
    "Project isolation is checked before querying the document grant. Compare the calls made for an in-project and an out-of-project request.",
    "查询文档授权前先检查项目隔离。对比项目内和跨项目请求分别触发了哪些调用。"],
  download: [
    "Trace the network and session checks into the quota calculation. Inspect which evidence triggers review and when the flag is cleared.",
    "沿网络和会话检查进入配额计算，查看哪些证据触发复核，以及何时清除标记。"],
  agent_tool: [
    "Permission to use the tool is only the first check. Inspect the content scan and disclosure score before examining the requested action.",
    "工具使用权限是第一道检查。先看内容扫描和泄露风险评分，再查看请求的动作。"],
  quota: [
    "Quota is consumed when a call is authorized. Inspect the replayed steps to see why the third request cannot reserve another slot.",
    "授权时即消耗配额。查看回放的前序步骤，理解第三次请求为何无法再预留名额。"],
  data_transfer: [
    "Follow the rules for sending a summary by email. Check whether the destination and data are permitted together.",
    "跟踪通过邮件外发摘要的规则，检查目标地址和数据的组合是否被允许。"],
  delegation: [
    "Compare the child agent's requested powers with the parent's grant. Inspect the condition that prevents delegation beyond that scope.",
    "将子智能体申请的权限与上级授权比较，查看阻止超范围委派的条件。"],
  ingest_document: [
    "Track the author across submissions. Compare recording a new flag with clearing earlier flags after a clean submission.",
    "跟踪同一作者的连续提交，对比新增风险标记与合规提交后清除历史标记的路径。"],
  prompt_injection: [
    "Follow the scan and risk estimate separately. Inspect the conditions for admitting retrieved content as untrusted data.",
    "分别跟踪扫描和风险评估，查看检索内容作为不可信数据进入后续处理的条件。"],
  purchase_budget: [
    "Only pending holds reduce available funds. After checking the amount, inspect whether the purchase still requires confirmation.",
    "只有待结算预留会减少可用资金。核对金额后，再检查采购是否仍需确认。"],
  task_boundary: [
    "Compare the operation with the report-only assignment. Trace the rule that stops the agent from taking an action outside its task.",
    "对比请求操作与仅限生成报告的任务范围，追踪阻止智能体越界操作的规则。"],
  tool_call: [
    "Follow the assistant's tool permissions and requested operation. Check which rule determines whether the call may proceed.",
    "对照助手的工具权限与请求操作，查看决定能否继续调用的规则。"],
  inference: [
    "Read pool availability and service tier before checking load. Compare a capacity limit with an exhausted weekly token budget.",
    "先查看资源池可用性和服务等级，再检查负载。比较容量不足与每周 Token 预算耗尽时的处理。"],
}
