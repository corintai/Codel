// Direct npm pack runs in the SDK directory. Link only for the duration
// of packaging and never overwrite or remove an unrelated README.
const fs = require("node:fs");
const path = require("node:path");
const source = path.resolve(__dirname, "../../docs/packages/typescript/README.md");
const target = path.resolve("README.md");
const sameFile = () => {
  const a = fs.statSync(source);
  const b = fs.lstatSync(target);
  return b.isFile() && a.dev === b.dev && a.ino === b.ino;
};

if (process.env.npm_lifecycle_event === "prepack") {
  // A prior interrupted pack may have left our link in place.
  if (!fs.existsSync(target) || !sameFile()) fs.linkSync(source, target);
} else if (process.env.npm_lifecycle_event === "postpack" && sameFile()) {
  fs.unlinkSync(target);
}
