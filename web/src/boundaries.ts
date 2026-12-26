// Search only observed outcome transitions. Never infer a result across an error.
export async function boundaries(min: number, max: number, evaluate: (n: number) => Promise<string>,
  progress: (count: number) => void, cancelled: () => boolean, limit = 72) {
  const samples = new Map<number, string>()
  const selected = new Set<number>()
  async function probe(n: number) {
    if (!samples.has(n) && samples.size < limit && !cancelled()) {
      samples.set(n, await evaluate(n))
      progress(samples.size)
    }
    return samples.get(n)
  }
  const queue: [number, number][] = []
  function add(a: number, b: number) {
    const left = samples.get(a), right = samples.get(b)
    if (left && right && left !== right) queue.push([a, b])
  }
  const grid = [...new Set(Array.from({ length: 9 }, (_, i) => Math.round(min + (max - min) * i / 8)))]
  for (const [i, n] of grid.entries()) {
    await probe(n)
    if (i) add(grid[i - 1], n)
  }
  while (queue.length && !cancelled()) {
    const [a, b] = queue.shift()!
    if (b - a === 1) {
      for (const n of [a - 1, a, b, b + 1]) {
        if (n >= min && n <= max && await probe(n)) selected.add(n)
      }
    } else {
      const mid = a + Math.floor((b - a) / 2)
      if (await probe(mid)) { add(a, mid); add(mid, b) }
    }
  }
  return [...samples.keys()].filter(n => !selected.size || selected.has(n) || !samples.get(n))
    .sort((a, b) => a - b).map(n => ({ n, outcome: samples.get(n)!, boundary: selected.has(n) }))
}
