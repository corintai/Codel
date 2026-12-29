const { Policy, Engine, checkSqlSchema, capabilities } = require(process.env.CODEL_TEST_INSTALLED ? '@corint/codel' : '../../packages/codel-sdk-typescript')
const assert = require('node:assert/strict')
{
  const windows = new Policy('examples/policies/fraud')
  try {
    assert.equal(windows.inspect('feature.declines_10m').node.window_seconds, 600)
    assert.deepEqual(windows.inspect('feature.payment_amount_previous_month').node.definition.window,
      { calendar: '1mo', include_current: false })
  } finally { windows.close() }
  const resources = require('./devices.json')
  assert.throws(() => new Engine('.', { bindings: resources }), /use resources/)
  assert.throws(() => new Engine('.', null), /expected engine options/)
  for (const value of [undefined, null]) {
    for (const cls of [Policy, Engine]) {
      assert.throws(() => cls.withResources('.', value), /expected a resource path/)
    }
    assert.throws(() => new Engine('.', { resources: value }), /expected a resource path/)
    assert.throws(() => checkSqlSchema(value), /expected a resource path/)
  }
  for (const cls of [Policy, Engine]) {
    const p = cls.withResources('packages/codel-sdk-python/examples/runtime-home/policy', resources)
    try {
      assert.equal(p.execute({ device: 'device-7' }, 0).outcome, 'REVIEW')
      assert.equal(capabilities().catalog_version, 12)
      assert.ok(p.inspect('pipeline.screen').impact.includes('registry.0'))
      const catalog = p.catalog()
      assert.equal(catalog.schema_version, 12)
      assert.equal(p.checkCatalog(catalog), catalog.revision)
      const pinned = JSON.parse(p.record({ device: 'device-7' }, 0).raw)
      pinned.catalog_revision = catalog.revision
      assert.throws(() => p.replay(pinned), e => e.diagnostic.code === 'E_REPLAY')
      assert.equal(p.replay(JSON.stringify(pinned), catalog).outcome, 'REVIEW')
      assert.throws(() => p.replay(pinned, { ...catalog, revision: '0'.repeat(64) }))
      const detailed = p.recordDetailed({ device: 'device-7' }, 0)
      assert.equal(detailed.details.pipeline.id, 'screen')
      const tape = JSON.parse(detailed.record.raw)
      assert.deepEqual(tape.observations, pinned.observations)
      tape.catalog_revision = catalog.revision
      assert.deepEqual(p.simulate(tape, catalog), pinned.result.Ok)
      assert.throws(() => p.simulate(tape), e => e.diagnostic.code === 'E_INCOMPARABLE')
      tape.observations.push({ ...tape.observations[0], response: { Ok: false } })
      assert.throws(() => p.simulate(tape, catalog), e =>
        e.diagnostic.code === 'E_INCOMPARABLE' && e.diagnostic.message.includes('ambiguous_observation'))
      assert.deepEqual(catalog.lists.flagged_devices, resources.provider[0].lists.flagged_devices)
    } finally { p.close() }
  }
}
if (process.env.CODEL_RELOAD) {
  const fs = require('node:fs')
  const source = process.env.CODEL_RELOAD + '/registry.cdl'
  const original = fs.readFileSync(source, 'utf8')
  const engine = new Engine(process.env.CODEL_RELOAD)
  const pinned = engine.snapshot()
  assert.equal(engine.reload(), pinned.revision)
  fs.writeFileSync(source, 'invalid: [')
  assert.throws(() => engine.reload(), e => !!e.diagnostic)
  assert.equal(engine.revision, pinned.revision)
  assert.equal(engine.execute({}, 0).outcome, 'PASS')
  fs.writeFileSync(source, original.replace('PASS', 'DECLINE'))
  assert.equal(engine.reload(), engine.revision)
  assert.notEqual(engine.revision, pinned.revision)
  assert.equal(engine.executeBatch([{}], 0)[0].outcome, 'DECLINE')
  engine.close()
  assert.equal(pinned.execute({}, 0).outcome, 'PASS')
  pinned.close()
  fs.writeFileSync(source, original)
  for (const reload of ['watch', 'poll']) {
    const live = new Engine(process.env.CODEL_RELOAD, { reload, debounceMs: 30, pollIntervalMs: 50 })
    try {
      assert.equal(live.reloadStatus().mode, reload)
      fs.writeFileSync(source, original.replace('PASS', 'DECLINE'))
      const end = Date.now() + 6000
      while (!live.reloadStatus().last_reload_success) {
        assert(Date.now() < end, JSON.stringify(live.reloadStatus()))
        Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 20)
      }
      assert.equal(live.execute({}, 0).outcome, 'DECLINE')
    } finally { live.close() }
    fs.writeFileSync(source, original)
  }
}
const calls = []
const facts = require('./request.json')
const contract = require('./expected.json')
const policy = new Policy('tests/policies/case-review', call => {
  calls.push(call.kind)
  return call.kind === 'commit' ? { committed: true } : { found: false }
})
try {
  assert.throws(() => policy.execute({}, 0), e => e.diagnostic.code === 'E_INPUT_SCHEMA')
  const result = policy.execute(facts, 0)
  const record = policy.record(facts, 0)
  assert.deepEqual(policy.replay(record), result)
  assert.deepEqual(policy.simulate(record), result)
  assert(record.trace_enabled && record.trace.length > 0)
  assert.deepEqual(result, { outcome: 'APPROVE', actions: [{ action: 'QUEUE_REVIEW' }] })
  assert.deepEqual(calls, ['state', 'state', 'commit', 'state', 'state', 'commit'])
  assert.deepEqual(policy.executeBatch([facts,facts],0), [result,result])
  assert.throws(() => policy.executeBatch([facts, {}, facts], 0),
    e => e.diagnostic.code === contract.batchError && e.diagnostic.message.startsWith('batch[1] '))
  console.log(policy.revision)
} finally {
  policy.close()
}

if (process.env.CODEL_TAPES) {
  const fs = require('node:fs')
  const calendar = new Policy('tests/bindings/calendar')
  try {
    const tape = JSON.parse(fs.readFileSync(process.env.CODEL_TAPES + '/calendar.json', 'utf8'))
    assert.deepEqual(calendar.replay(tape), tape.result.Ok)
    assert.deepEqual(calendar.simulate(tape), tape.result.Ok)
  } finally { calendar.close() }
  const p = new Policy('tests/bindings/numeric')
  const path = name => process.env.CODEL_TAPES + '/' + name + '.json'
  try {
    const tape = p.record({amount: 650, label: '审批'}, 0)
    const expected = contract.numeric.set
    const detailed = p.recordDetailed({ amount: 650, label: '审批' }, 0)
    assert.ok(detailed.details.pipeline && !detailed.details.truncated)
    assert.deepEqual(p.replay(detailed.record), contract.numeric)
    assert.deepEqual(p.simulate(detailed.record), contract.numeric)
    assert.deepEqual(p.replay(tape).set, expected)
    assert.deepEqual(p.replay(JSON.parse(JSON.stringify(tape))).set, expected)
    assert.throws(() => p.replay(tape.raw.replace('325.0','326.0')), e => e.diagnostic.code === 'E_REPLAY')
    if (process.env.CODEL_VERIFY_TAPES) {
      for (const name of ['python','java','go','node']) {
        const raw = fs.readFileSync(path(name),'utf8')
        assert.deepEqual(p.replay(raw), contract.numeric)
        assert.deepEqual(p.simulate(raw), contract.numeric)
      }
    } else fs.writeFileSync(path('node'), tape.raw)
  } finally { p.close() }
}

let attempts = 0
const lostAck = new Policy('tests/policies/case-review', call => {
  if (call.kind !== 'commit') return {found: false}
  attempts++
  throw Object.assign(new Error(), {code: 'E_TIMEOUT'})
})
try {
  const failed = lostAck.record(facts, 0)
  assert.throws(() => lostAck.replay(failed),
    e => e.diagnostic.code === contract.unknownCommit && e.diagnostic.message.includes('commit outcome unknown'))
  assert.equal(attempts, 1)
} finally { lostAck.close() }

async function checkAsync() {
  if (process.env.CODEL_SLOW_RESOURCES) {
    const slow = Policy.withResources('tests/policies/parallel-table', process.env.CODEL_SLOW_RESOURCES)
    try {
      const controller = new AbortController()
      const timer = setTimeout(() => controller.abort(), 50)
      await assert.rejects(slow.executeAsync({amount: 10}, 120, controller.signal), {name: 'AbortError'})
      clearTimeout(timer)
    } finally { slow.close() }
  }
  if (process.env.CODEL_TEST_RESOURCES) {
    const { checked } = checkSqlSchema(process.env.CODEL_TEST_RESOURCES)
    assert.equal(checked.length, 1)
    assert.deepEqual(checkSqlSchema(process.env.CODEL_TEST_RESOURCES, checked[0]).checked, checked)
    const bound = Engine.withResources('tests/bindings/runtime', process.env.CODEL_TEST_RESOURCES)
    try {
      assert.equal(bound.reload(), bound.revision)
      const input = {user_id: 'alice'}
      const expected = {outcome: 'DECLINE', set: {count: 12}}
      assert.deepEqual(bound.execute(input, 120), expected)
      const tape = JSON.parse(bound.record(input, 120).raw)
      const detailed = bound.recordDetailed(input, 120).record
      const saved = JSON.parse(detailed.raw)
      assert.equal(saved.evidence.length, 1)
      assert.equal(saved.evidence[0].id, 'transaction_count_5m')
      assert.equal(saved.feature_freshness.transaction_count_5m.watermark, 115)
      assert.deepEqual(saved.evidence, tape.evidence)
      assert.deepEqual(saved.feature_freshness, tape.feature_freshness)
      assert.deepEqual(bound.replay(detailed), expected)
      if (process.env.CODEL_TAPES) {
        const journal = process.env.CODEL_TAPES + '/actions.sqlite'
        const report = bound.dispatch(input, 120, 'rq_shared', journal)
        assert.equal(report.request_id, 'rq_shared')
        assert.deepEqual(report.decision, expected)
        assert.deepEqual(bound.recoverActions('rq_shared', journal), report)
        assert.deepEqual(bound.actionStatus(journal, 'rq_shared'), report)
      }
      assert.deepEqual(await bound.executeAsync(input, 120), expected)
      assert.throws(() => bound.execute({user_id:'bob'}, 120), e => e.diagnostic.code === 'E_FEATURE_FRESHNESS')
    } finally { bound.close() }
  }
  const historyCalls = []
  const history = new Policy('tests/bindings/history', call => {
    historyCalls.push(call.id)
    throw Object.assign(new Error('missing history'), {code:'E_AS_OF_UNAVAILABLE'})
  })
  const numbers = new Policy('tests/bindings/numeric')
  try {
    const unavailable = e => e.diagnostic.code === 'E_AS_OF_UNAVAILABLE'
    assert.throws(() => history.execute({}, 0), unavailable)
    await assert.rejects(history.executeAsync({}, 0), unavailable)
    assert.deepEqual(historyCalls, ['score', 'score'])
    for (const token of ['100000', '100000.0', '1e5']) {
      assert.equal(numbers.execute({amount: JSON.parse(token), label:'x'}, 0).set.half, 50000)
    }
  } finally {
    history.close()
    numbers.close()
  }
  const started = []
  const group = new Policy('tests/policies/parallel-table', async call => {
    started.push(call.args.operation)
    await new Promise(resolve => setImmediate(resolve))
    assert.equal(started.length, 2)
    return { status: 200, body: call.args.operation === 'credit' ? {score:750} : {monthly:20000} }
  })
  try {
    assert.deepEqual(await group.executeAsync({amount:10},0), contract.parallel)
  } finally { group.close() }
  const p = new Policy('tests/policies/case-review', call =>
    call.kind === 'commit' ? {committed:true} : {found:false})
  try {
    assert.deepEqual(await p.executeAsync(facts,0), p.execute(facts,0))
    const expected = p.execute(facts, 0)
    const sync = p.provider
    p.provider = async call => {
      await new Promise(resolve => setImmediate(resolve))
      return sync(call)
    }
    assert.deepEqual(await Promise.all([p.executeAsync(facts,0), p.executeAsync(facts,0)]), [expected,expected])
    const controller = new AbortController()
    p.provider = async () => { controller.abort(); return {found:false} }
    await assert.rejects(p.executeAsync(facts,0,controller.signal), e => e.name === 'AbortError')
    await assert.rejects(p.executeAsync({},0), e => e.diagnostic.code === 'E_INPUT_SCHEMA')
  } finally { p.close() }
}
checkAsync().catch(error => { console.error(error); process.exitCode = 1 })
