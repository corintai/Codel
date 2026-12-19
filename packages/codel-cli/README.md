# Codel CLI

Put the `codel` executable on your PATH. Run these commands in a directory where `demo` does not exist.

```sh
codel init --policy demo
codel test --policy demo
codel explain --policy demo
```

The generated request returns `REVIEW`. Use `codel --help` to list commands
or `codel <command> --help` for the options in your build.

Use `codel spec` for the offline language index and `codel skill` for the agent
instructions. The archive includes `spec/` and `skills/codel-toolkit/`.
Run `codel upgrade --check` to inspect updates.

[Current documentation](https://github.com/corintai/Codel/tree/main/docs) · [Releases](https://github.com/corintai/Codel/releases)
