const { Policy } = require(process.env.CODEL_TEST_INSTALLED ? '@corint/codel' : '../../packages/codel-sdk-typescript')
const assert = require('node:assert/strict')
const calls = []
const facts = require('./request.json')
const policy = new Policy('tests/policies/case-review', call => {
  calls.push(call.kind)
  return call.kind === 'commit' ? { committed: true } : { found: false }
})
try {
  assert.throws(() => policy.execute({}, 0), e => e.diagnostic.code === 'E_INPUT_SCHEMA')
  const result = policy.execute(facts, 0)
  const record = policy.record(facts, 0)
  assert.deepEqual(policy.replay(record), result)
  assert(record.trace.length > 0)
  assert.deepEqual(result, { outcome: 'APPROVE', actions: ['QUEUE_REVIEW'] })
  assert.deepEqual(calls, ['state', 'state', 'commit', 'state', 'state', 'commit'])
  assert.deepEqual(policy.executeBatch([facts,facts],0), [result,result])
  console.log(policy.revision)
} finally {
  policy.close()
}

if (process.env.CODEL_TAPES) {
  const fs = require('node:fs')
  const p = new Policy('tests/bindings/numeric')
  const path = name => process.env.CODEL_TAPES + '/' + name + '.json'
  try {
    const tape = p.record({amount: 650, label: '审批'}, 0)
    const expected = {half:325, label:'审批', limit:Number.MAX_SAFE_INTEGER}
    assert.deepEqual(p.replay(tape).set, expected)
    assert.deepEqual(p.replay(JSON.parse(JSON.stringify(tape))).set, expected)
    assert.throws(() => p.replay(tape.raw.replace('325.0','326.0')), e => e.diagnostic.code === 'E_REPLAY')
    if (process.env.CODEL_VERIFY_TAPES) {
      for (const name of ['python','java','go','node'])
        assert.deepEqual(p.replay(fs.readFileSync(path(name),'utf8')).set, expected)
    } else fs.writeFileSync(path('node'), tape.raw)
  } finally { p.close() }
}

async function checkAsync() {
  const started = []
  const group = new Policy('tests/policies/parallel-table', async call => {
    started.push(call.args.operation)
    await new Promise(resolve => setImmediate(resolve))
    assert.equal(started.length, 2)
    return { status: 200, body: call.args.operation === 'credit' ? {score:750} : {monthly:20000} }
  })
  try {
    assert.deepEqual(await group.executeAsync({amount:10},0), {outcome:'APPROVE',set:{limit:500000}})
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
