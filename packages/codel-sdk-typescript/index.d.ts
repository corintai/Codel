export type Json = null | boolean | number | string | Json[] | { [key: string]: Json }
export type Data = { [key: string]: Json }
export type Provider = (call: Data, signal?: AbortSignal) => Json | Promise<Json>
export class CodelError extends Error { readonly diagnostic: Data }
export class StateConflict extends Error {}
export function validate(source: string): number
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
  static withBindings(root: string, bindings: string, entry?: string, input?: string): Policy
  readonly revision: string
  provider?: Provider
  execute(facts: Data, asOf: number): Data
  executeBatch(requests: Data[], asOf: number): Data[]
  executeAsync(facts: Data, asOf: number, signal?: AbortSignal): Promise<Data>
  record(facts: Data, asOf: number): CodelRecord
  replay(record: CodelRecord | string | Data): Data
  close(): void
}
