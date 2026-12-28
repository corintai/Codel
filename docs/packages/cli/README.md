# Codel CLI

Put the `codel` executable on your PATH. Run these commands in a directory where `demo` does not exist.

```sh
codel init --policy demo
codel test --policy demo
codel explain --policy demo
```

The generated request returns `REVIEW`. Use `codel --help` to list commands
or `codel <command> --help` for the options in your build.

Run `codel playground --policy demo` to try changes in your browser, or
`codel playground --examples` to replay the bundled examples offline.
Keep the launch URL private. Stop the server with Ctrl+C.

Use `codel spec` for the offline language index and `codel skill` for the agent
instructions. The archive includes `spec/` and `skills/codel-toolkit/`.
Run `codel upgrade --check` to inspect updates.

[Current documentation](https://github.com/corintai/Codel/tree/main/docs) · [Releases](https://github.com/corintai/Codel/releases)

Standard includes SQLite and HTTP/HTTPS. Use `codel capabilities` to check
the edition and connectors. Switch standalone installations at the same
version with `codel upgrade --full` or `codel upgrade --standard`. Use
`codel upgrade --rollback` to restore the previous standalone executable.
Built-in Playground scenarios can prompt for Full before starting Docker.
