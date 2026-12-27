import test from "node:test"
import assert from "node:assert/strict"
import { checkRequest, formatJson } from "./src/request.ts"

const sample = { amount: 1000, nested: { active: true, order: [1, 2] } }
const original = JSON.stringify(sample)

test("whitespace, object order and equivalent numbers keep the example checks", () => {
  const source = '{"nested": {"order":[1,2], "active":true}, "amount": 1000.0}'
  assert.deepEqual(checkRequest(source, sample, original), { error: null, edited: false, stale: false })
})

test("actual edits and stale results are independent", () => {
  for (const changed of [
    { ...sample, amount: 4000 },
    { ...sample, nested: { active: 1, order: [1, 2] } },
    { ...sample, nested: { active: true, order: [2, 1] } },
    { ...sample, extra: null },
  ]) {
    const input = JSON.stringify(changed)
    assert.equal(checkRequest(input, sample, original).edited, true)
    assert.equal(checkRequest(input, sample, original).stale, true)
    assert.equal(checkRequest(input, sample, input).stale, false)
  }
})

test("invalid drafts cannot be run", () => {
  assert.equal(checkRequest("{", sample).error, "json")
  for (const input of ["[]", "null", "false", "12"]) {
    assert.equal(checkRequest(input, sample).error, "object")
  }
})

test("edits to adjacent 64-bit integers invalidate the previous result", () => {
  const source = '{"id":9007199254740993}'
  assert.equal(checkRequest(source, {}, '{"id":9007199254740992}').stale, true)
  assert.equal(checkRequest('{"id":1.0000000000000000001}', {}, '{"id":1}').stale, true)
  assert.equal(checkRequest('{"id":2,"id":1}', {}, '{"id":1}').stale, true)
  assert.equal(checkRequest('{"id":"a:9007199254740993"}', { id: "a:9007199254740993" }).edited, false)
  assert.equal(checkRequest(" " + source, {}, source).stale, false)
  assert.equal(checkRequest(source, {}, "{").stale, true)
})

test("request layout is independent of suite indentation and compact input", () => {
  const expected = JSON.stringify(sample, null, 2)
  const nested = expected.replaceAll("\n", "\n          ")
  assert.equal(formatJson(nested), expected)
  assert.equal(formatJson(original), expected)
  assert.equal(formatJson(expected), expected)
  assert.equal(formatJson(original, true), '{"amount": 1000, "nested": {"active": true, "order": [1, 2]}}')
})

test("formatting preserves exact literals, string spaces, empty containers and duplicate keys", () => {
  const raw = '{"n":9007199254740993,"n":-0.0400e+02,"a":[{},[],"a  b: , \\" \\\\ \\u4e2d"]}'
  const expected = '{\n  "n": 9007199254740993,\n  "n": -0.0400e+02,\n  "a": [\n    {},\n    [],\n    "a  b: , \\" \\\\ \\u4e2d"\n  ]\n}'
  assert.equal(formatJson(raw), expected)
  assert.equal(formatJson(expected), expected)
  assert.equal(checkRequest(expected, {}, raw).stale, false)
})
