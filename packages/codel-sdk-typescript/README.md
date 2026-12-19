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

Create `demo` with `codel init --policy demo`. See the [type declarations](index.d.ts) for the public API.

[Current documentation](https://github.com/corintai/Codel/tree/main/docs) · [Source repository](https://github.com/corintai/Codel)
