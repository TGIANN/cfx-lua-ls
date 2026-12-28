# Check a whole server (CLI)

```sh
cfx-lua-ls check path/to/resources
```

Every resource is read with its manifest; escrow-encrypted files are skipped.
`--format sarif` writes SARIF 2.1.0, `--fix` applies the quick fixes in place,
`--fail-on <level>` sets the exit code for CI, `--strict` turns on the stricter
type checks and fails on warnings, `--coverage` reports how many locals have a
known type (`--min-coverage 90` fails under 90 %). All options are in
[docs/CONFIGURATION.md](CONFIGURATION.md#check-options).

```sh
cfx-lua-ls stream path/to/resources
```

checks the stream folders: unreadable, oversized and duplicate files
(`--format text|json`, `--fail-on error|warning`).

## Run a server command

```sh
cfx-lua-ls rcon path/to/resources/my-resource ensure my-resource
```

runs a console command on the FXServer on this machine, then prints its answer
and what the console logged after it. The path is any file or folder of the
server. `--wait <seconds>` before the command covers a longer time (default 1; 0
prints the answer alone). Exit code 1: the command could not be sent, or got no answer. The setup is
in [FEATURES.md](FEATURES.md#your-local-server).

## In GitHub Actions

The repository is also an action: it downloads a released `cfx-lua-ls`, checks
the paths given, sends the results to code scanning and fails the step at the
chosen level.

```yaml
permissions:
  contents: read
  security-events: write
steps:
  - uses: actions/checkout@v4
  - uses: TGIANN/cfx-lua-ls@v1
    with:
      path: resources      # folders or files, separated by spaces (default .)
      fail-on: error       # error, warning, information, hint or none
      sarif: true          # upload to code scanning
```
