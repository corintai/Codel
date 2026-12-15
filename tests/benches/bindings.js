'use strict'
const { Policy } = require('../../packages/codel-sdk-typescript')
const facts = require('../bindings/request.json')
const provider = call => call.kind === 'commit' ? { committed: true } : { found: false }

async function main() {
  const p = new Policy('tests/policies/case-review', provider)
  try {
    console.log('method,p50_ns,p95_ns,p99_ns')
    for (const mode of ['execute', 'executeAsync']) {
      const samples = []
      for (let i = 0; i < 1100; i++) {
        const start = process.hrtime.bigint()
        const value = mode === 'execute' ? p.execute(facts, 0) : await p.executeAsync(facts, 0)
        const elapsed = Number(process.hrtime.bigint() - start)
        if (value.outcome !== 'APPROVE') throw new Error('benchmark mismatch')
        if (i >= 100) samples.push(elapsed)
      }
      samples.sort((a, b) => a - b)
      console.log(['node_' + mode, samples[499], samples[949], samples[989]].join(','))
    }
  } finally { p.close() }
}
main().catch(error => { console.error(error); process.exitCode = 1 })
