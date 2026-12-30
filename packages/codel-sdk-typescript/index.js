'use strict'
const koffi = require('koffi')
// Suspended evaluations can resume inside a nested expression. Reserve
// the same stack as synchronous calls before Koffi allocates its pools.
const stackBytes = 2 * 1024 * 1024
if (koffi.config().async_stack_size < stackBytes) {
  try { koffi.config({ async_stack_size: stackBytes }) }
  catch { /* A host may already have initialized Koffi. Check before dispatch. */ }
}
function nativeLibrary() {
  if (process.env.CODEL_LIBRARY) return process.env.CODEL_LIBRARY
  const name = `@corint/codel-${process.platform}-${process.arch}`
  const metadata = require(`${name}/package.json`)
  if (metadata.version !== require('./package.json').version)
    throw new Error(`Mismatched Codel runtime: ${name}@${metadata.version}`)
  return require.resolve(name)
}
const lib = koffi.load(nativeLibrary())
const callback = koffi.proto('void CodelCallback(uintptr_t ctx, const char *call, void *sink)')
const invoke = lib.func('void *codel_invoke(const char *request, CodelCallback *cb, uintptr_t ctx)')
const reply = lib.func('void codel_reply(void *sink, const char *response)')
const release = lib.func('void codel_free(void *response)')

class CodelError extends Error {
  constructor(diagnostic) {
    super(diagnostic.message)
    this.diagnostic = diagnostic
  }
}
class StateConflict extends Error {}
function failure(error) {
  if (error instanceof StateConflict) return { error: 'E_STATE_CONFLICT' }
  const code = error instanceof CodelError ? error.diagnostic.code : error?.code
  if (['E_FEATURE_FRESHNESS', 'E_AS_OF_UNAVAILABLE', 'E_BINDING', 'E_EXECUTION_LIMIT', 'E_LIST_UNAVAILABLE',
       'E_TIMEOUT', 'E_TRANSPORT', 'E_STATE_CONFLICT', 'E_STATE_ROUTE', 'E_PROVIDER_BUSY'].includes(code)) return { error: code }
  if (error?.name === 'TimeoutError') return { error: 'E_TIMEOUT' }
  return { error: 'E_PROVIDER' }
}
async function advance(args) {
  if (koffi.config().async_stack_size < stackBytes) {
    throw new Error('Configure Koffi async_stack_size >= 2097152 before loading native libraries')
  }
  const wire = encode(args)
  const ptr = await new Promise((resolve, reject) => {
    invoke.async(wire, null, 0, (err, value) => err ? reject(err) : resolve(value))
  })
  return decode(ptr)
}
function encode(value) {
  return JSON.stringify(value, (_, item) => {
    if (typeof item === 'number' && !Number.isFinite(item)) throw new TypeError('nonfinite number')
    return item
  })
}
function adapter(provider) {
  return (_, call, sink) => {
    try {
      const result = provider(JSON.parse(call))
      if (result && typeof result.then === 'function') throw new TypeError('synchronous provider required')
      reply(sink, encode({ ok: result }))
    } catch (error) {
      reply(sink, encode(failure(error)))
    }
  }
}
function request(args, provider) {
  return decode(invoke(encode(args), provider ? adapter(provider) : null, 0))
}
function decode(ptr) {
  try {
    const response = JSON.parse(koffi.decode(ptr, 'char', -1))
    if (response.error) throw new CodelError(response.error)
    return response.ok
  } finally {
    release(ptr)
  }
}
// Preserve numeric tokens (including 325.0 and -0.0) across the JS boundary.
// Parsed fields are read-only views. Replay always checks the original bytes.
class CodelRecord {
  constructor(raw) {
    if (typeof raw !== 'string') throw new TypeError('expected serialized Codel record')
    const data = JSON.parse(raw)
    if (!data || typeof data.revision !== 'string' || !Array.isArray(data.trace)) {
      throw new TypeError('invalid Codel record')
    }
    this.raw = raw
    Object.freeze(this)
  }
  get feature_freshness() { return JSON.parse(this.raw).feature_freshness }
  get trace_enabled() { return JSON.parse(this.raw).trace_enabled }
  get trace() { return JSON.parse(this.raw).trace }
  get revision() { return JSON.parse(this.raw).revision }
  get result() { return JSON.parse(this.raw).result }
  get observations() { return JSON.parse(this.raw).observations }
  get facts() { return JSON.parse(this.raw).facts }
  get as_of() { return JSON.parse(this.raw).as_of }
  get limits() { return JSON.parse(this.raw).limits }
  toJSON() { return this.raw }
}
function requireResources(resources) {
  if (resources == null) throw new TypeError('expected a resource path or configuration object')
}
class Policy {
  constructor(root, provider, entry = 'registry.yaml', input = 'input-schema.yaml', resources, reload) {
    if (provider && resources !== undefined) throw new TypeError('choose resources or a callback')
    const op = this instanceof Engine ? 'open' : 'compile'
    const result = request({ op, root, entry, input, resources, reload, host_provider: provider != null })
    this._attach(result, provider)
  }
  _attach(result, provider) {
    this.handle = result.handle
    this._revision = result.revision
    this.managed = result.managed
    if (this.managed) Object.defineProperty(this, 'provider', { value: undefined, writable: false })
    else this.provider = provider
  }
  get revision() { return this._revision }
  inspect(resource) { return request({ op: 'inspect', handle: this.handle, resource }) }
  catalog() { return request({ op: 'catalog', handle: this.handle }) }
  static withResources(root, resources, entry, input) {
    requireResources(resources)
    return new this(root, undefined, entry, input, resources)
  }
  executeResponse(facts, asOf, trace = false) {
    return request({ op: 'execute_response', handle: this.handle, facts, as_of: asOf, trace }, this.provider)
  }
  execute(facts, asOf) {
    return request({ op: 'execute', handle: this.handle, facts, as_of: asOf }, this.provider)
  }
  dispatch(facts, asOf, requestId, journal) {
    return request({ op: 'dispatch', handle: this.handle, facts, as_of: asOf, request_id: requestId, journal }, this.provider)
  }
  recoverActions(requestId, journal) {
    return request({ op: 'recover_actions', handle: this.handle, request_id: requestId, journal }, this.provider)
  }
  actionStatus(journal, requestId) {
    return request({ op: 'action_status', handle: this.handle, request_id: requestId, journal })
  }
  abandonAction(journal, requestId) {
    return request({ op: 'abandon_action', handle: this.handle, request_id: requestId, journal })
  }
  executeBatch(requests, asOf) {
    return request({ op: 'execute_batch', handle: this.handle, facts: requests, as_of: asOf }, this.provider)
  }
  async executeAsync(facts, asOf, signal) {
    const { handle, provider } = this
    signal?.throwIfAborted()
    if (signal && this.managed) {
      const run = request({ op: 'reserve_run', handle })
      let abort
      try {
        const aborted = new Promise((_, reject) => {
          abort = () => reject(signal.reason)
          signal.addEventListener('abort', abort, { once: true })
        })
        const step = await Promise.race([aborted, advance({ op: 'start', handle, facts, as_of: asOf, run })])
        return step.result
      } finally {
        signal.removeEventListener('abort', abort)
        if (this.handle === handle) {
          try { request({ op: 'interrupt_run', handle, run }) } catch { /* Already closed or completed. */ }
        }
      }
    }
    let step = await advance({ op: 'start', handle, facts, as_of: asOf })
    while (step.pending) {
      const pending = step.pending
      try {
        signal?.throwIfAborted()
        const invoke = async call => {
          if (!provider) return { error: 'E_BINDING' }
          try { return { ok: await provider(call, signal) } }
          catch (error) { return failure(error) }
        }
        const reply = step.siblings
          ? { responses: await Promise.all([step.call, ...step.siblings].map(invoke)) }
          : { response: await invoke(step.call) }
        signal?.throwIfAborted()
        step = await advance({ op: 'resume', handle, pending, ...reply })
      } catch (error) {
        try { request({ op: 'cancel', handle, pending }) } catch { /* Already consumed or closed. */ }
        throw error
      }
    }
    return step.result
  }
  record(facts, asOf) {
    return new CodelRecord(request({ op: 'record_json', handle: this.handle, facts, as_of: asOf }, this.provider))
  }
  recordDetailed(facts, asOf) {
    const { record, details } = request({ op: 'record_detailed', raw: true, handle: this.handle, facts, as_of: asOf }, this.provider)
    return { record: new CodelRecord(record), details }
  }
  checkCatalog(catalog) { return request({ op: 'check_catalog', handle: this.handle, catalog }) }
  simulate(record, catalog) {
    return request({ op: 'simulate', handle: this.handle, record: record instanceof CodelRecord ? record.raw : record, catalog })
  }
  replay(record, catalog) { return request({ op: 'replay', handle: this.handle, record: record instanceof CodelRecord ? record.raw : record, catalog }) }
  close() { request({ op: 'close', handle: this.handle }); this.handle = 0 }
}
class Engine extends Policy {
  constructor(root, options = {}, entry, input) {
    if (typeof options === 'function') options = { provider: options }
    if (options === null || typeof options !== 'object' || Array.isArray(options)) {
      throw new TypeError('expected engine options or a provider callback')
    }
    if ('resources' in options) requireResources(options.resources)
    if ('bindings' in options) throw new TypeError('use resources for resource configuration')
    const { provider, resources, reload = 'manual', debounceMs, pollIntervalMs } = options
    super(root, provider, options.entry ?? entry, options.input ?? input, resources,
      { mode: reload, debounce_ms: debounceMs, poll_interval_ms: pollIntervalMs })
  }
  static withResources(root, resources, entry, input, options) {
    return new Engine(root, { ...options, resources, entry, input })
  }
  reloadStatus() { return request({ op: 'reload_status', handle: this.handle }) }
  get revision() { return request({ op: 'revision', handle: this.handle }) }
  reload() { return request({ op: 'reload', handle: this.handle }) }
  snapshot() {
    const pinned = Object.create(Policy.prototype)
    pinned._attach(request({ op: 'snapshot', handle: this.handle }), this.provider)
    return pinned
  }
}
function checkSqlSchema(resources, provider) {
  requireResources(resources)
  return request({ op: 'check_sql_schema', resources, provider_id: provider })
}
module.exports = { capabilities: () => request({ op: 'capabilities' }), Engine, Policy, CodelRecord, CodelError, StateConflict, checkSqlSchema, validate: source => request({ op: 'validate', source }) }
