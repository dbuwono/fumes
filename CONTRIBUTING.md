# Contributing to fumes

Thanks for helping. Bug reports, provider fixes, and small focused pull
requests are all welcome. For a larger change, please open an issue first so we
can agree on the approach.

## Building

```sh
cargo build                      # debug binary
scripts/bundle.sh                # release build in target/fumes.app
scripts/bundle.sh --install      # build, copy to /Applications, and open
```

Before opening a pull request, make sure these pass:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Running with sample data

You can run fumes without touching your real accounts. Point `FUMES_HOME` at a
directory that holds a `config.toml` and a `state.json` with the readings you
want to show. fumes then reads everything from that directory, skips the
Keychain, and makes no network requests.

```sh
FUMES_HOME=/path/to/demo FUMES_DEMO_OPEN=1 target/fumes.app/Contents/MacOS/fumes
```

- `FUMES_DEMO_OPEN=1` opens the popover on launch.
- `-AppleInterfaceStyle Light` or `Dark` forces the appearance for that run.
- In this mode fumes prints the popover frame as `x,y,width,height`, ready for
  `screencapture -x -R`.

## Adding or fixing a provider

Each provider has a credential reader in `src/creds.rs`, a request in
`src/fetch.rs`, and a response parser in its own module (`src/claude.rs`,
`src/codex.rs`, `src/opencode.rs`). Parser tests run against the JSON samples in
`tests/fixtures`. Please add a sample for any new response shape, with every
token and ID replaced by a fake value.
