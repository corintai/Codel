export type Json = null | boolean | number | string | Json[] | { [key: string]: Json }
export type Data = { [key: string]: Json }
/** Decoded contents of a resources.yaml file. */
export type ResourceConfig = Data
export type Provider = (call: Data, signal?: AbortSignal) => Json | Promise<Json>
export class CodelError extends Error { readonly diagnostic: Data }
export class StateConflict extends Error {}
export function capabilities(): Data
export function validate(source: string): number
export function checkSqlSchema(resources: string | ResourceConfig, provider?: string): {
  checked: string[], unverified: string[]
}
export class CodelRecord {
  constructor(raw: string)
  readonly raw: string
  readonly feature_freshness?: Record<string, Data>
  readonly trace_enabled?: boolean
  readonly trace: Json[]
  readonly revision: string
  readonly result: Data
  readonly observations: Json[]
  readonly facts: Data
  readonly as_of: number
  readonly limits: Data
  toJSON(): string
}
export class Policy {
  constructor(root: string, provider?: Provider, entry?: string, input?: string)
  static withResources(root: string, resources: string | ResourceConfig, entry?: string, input?: string): Policy
  inspect(resource?: string): Data
  catalog(): Data
  readonly revision: string
  provider?: Provider
  /** Trace operands are for trusted diagnostics only. */
  executeResponse(facts: Data, asOf: number, trace?: boolean): { execution_id: string, decision: Data, trace?: Data }
  execute(facts: Data, asOf: number): Data
  dispatch(facts: Data, asOf: number, requestId: string, journal: string): Data
  recoverActions(requestId: string, journal: string): Data
  actionStatus(journal: string, requestId?: string): Data
  abandonAction(journal: string, requestId: string): Data
  executeBatch(requests: Data[], asOf: number): Data[]
  executeAsync(facts: Data, asOf: number, signal?: AbortSignal): Promise<Data>
  record(facts: Data, asOf: number): CodelRecord
  recordDetailed(facts: Data, asOf: number): { record: CodelRecord, details: { pipeline: Json, features: Data, summary: Json, truncated: boolean } }
  checkCatalog(catalog: Data): string
  simulate(record: CodelRecord | string | Data, catalog?: Data): Data
  replay(record: CodelRecord | string | Data, catalog?: Data): Data
  close(): void
}
export type ReloadMode = 'manual' | 'watch' | 'poll'
export interface ReloadOptions {
  reload?: ReloadMode
  debounceMs?: number
  pollIntervalMs?: number
}
export interface EngineOptions extends ReloadOptions {
  provider?: Provider
  resources?: string | ResourceConfig
  entry?: string
  input?: string
}
export interface ReloadStatus {
  mode: ReloadMode
  status: 'manual' | 'watching' | 'polling'
  revision: string
  attempts: number
  last_reload_at: string | null
  last_reload_success: boolean | null
  last_error: string | null
}
export class Engine extends Policy {
  constructor(root: string, options?: EngineOptions | Provider, entry?: string, input?: string)
  static withResources(root: string, resources: string | ResourceConfig, entry?: string, input?: string, options?: ReloadOptions): Engine
  reloadStatus(): ReloadStatus
  reload(): string
  snapshot(): Policy
}
