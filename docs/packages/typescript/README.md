# Codel TypeScript SDK

Install with `npm install @corint/codel` and keep optional dependencies enabled. The package includes the platform runtime and the offline language specification.

From your application directory, run `codel init --policy demo` once with the
[Codel CLI](https://github.com/corintai/Codel/blob/main/README.md#run-your-first-decision).
Run the example from the same directory so the SDK can load `demo/`.

```js
const { Policy } = require("@corint/codel");
const policy = new Policy("demo");
try {
  console.log(policy.execute({ amount: 99 }, 1767225600));
} finally {
  policy.close();
}
```

See the bundled `index.d.ts` for the public API.

[TypeScript SDK](https://github.com/corintai/Codel/blob/main/docs/sdk/typescript.md) · [Source repository](https://github.com/corintai/Codel)
