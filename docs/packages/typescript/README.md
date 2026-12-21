# Codel TypeScript SDK

Install with `npm install @corint/codel` and keep optional dependencies enabled. The package includes the platform runtime and the offline language specification.

```js
const { Policy } = require("@corint/codel");
const policy = new Policy("demo");
try {
  console.log(policy.execute({ amount: 99 }, 1767225600));
} finally {
  policy.close();
}
```

Create `demo` with `codel init --policy demo`. See the bundled `index.d.ts` for the public API.

[TypeScript SDK](https://github.com/corintai/Codel/blob/main/docs/sdk/typescript.md) · [Source repository](https://github.com/corintai/Codel)
