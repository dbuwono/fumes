<p align="center"><img src="assets/icon.png" width="128" alt="fumes icon"></p>

# fumes

**Know when you're running on fumes.** fumes is a native macOS menu bar app that
shows how much of your Claude Code, Codex, and OpenCode Go usage is left, so a
limit never catches you mid-task.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/popover-dark.png">
    <img src="assets/screenshots/popover-light.png" width="412" alt="The fumes popover with three Claude accounts and Codex. The Work account's session is at 94% and fumes estimates it runs out in about fifteen minutes.">
  </picture>
</p>

- Every Claude Code account side by side, each with its own session and weekly
  usage, plus Codex and OpenCode Go
- A popover with pace and reset countdowns, and an estimate of when you'll run
  out if you keep going at the current rate
- Alerts at 80% and 95%, once per reset cycle
- Native AppKit and Rust: a single small binary, no Electron, no background
  helpers, ~13 MB of memory and no CPU while idle

## Install

With [Homebrew](https://brew.sh/):

```sh
brew install --cask dbuwono/tap/fumes
```

Or **[download fumes for macOS](https://github.com/dbuwono/fumes/releases/latest/download/fumes.dmg)**
(macOS 13 or later, Apple silicon and Intel), open the disk image, and drag
**fumes** to Applications. Release notes for every
version are on the [releases page](https://github.com/dbuwono/fumes/releases).

To start fumes when you log in, open **System Settings → General → Login Items**
and add it under **Open at Login**.

### Build from source

You need the Xcode Command Line Tools and a stable Rust toolchain.

```sh
git clone https://github.com/dbuwono/fumes.git
cd fumes
scripts/bundle.sh --install
```

This builds `target/fumes.app`, copies it to `/Applications`, and opens it.

## Usage

fumes reads the accounts you're already signed in to with the Claude Code,
Codex, and OpenCode CLIs. There is nothing to sign in to in fumes itself.

Click the menu bar item to open the popover. Press ⌘R to refresh (at most once
a minute) and ⌘Q to quit.

## Configuration

Settings are optional and live in `~/.config/fumes/config.toml`:

```toml
# Providers shown in the menu bar, in order. The popover always shows all.
menubar = ["claude", "codex", "opencode"]

# Set to false to turn off usage alerts.
notifications = true

# One entry per Claude Code account, each with its own config directory.
[[claude]]
label = "Personal"
config_dir = "~/.claude"

[[claude]]
label = "Work"
config_dir = "~/.claude-work"
```

Without a config file, fumes shows Claude (`~/.claude`) and Codex in the menu
bar. Restart fumes after editing the file.

## Privacy

fumes has no telemetry and no server of its own.

- It reads your existing CLI credentials from the macOS Keychain or the CLIs'
  own files, read-only, and sends each one only to its own provider:
  `api.anthropic.com`, `chatgpt.com`, or `opencode.ai`.
- It keeps recent usage readings and alert history in
  `~/Library/Application Support/fumes/state.json`.

The usage endpoints fumes calls are not public APIs. They can change without
notice, and a provider update may break a meter until fumes catches up.

## Contributing

Issues and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md)
for how to build, test, and run fumes with sample data.

## Credits

Provider logos come from [Simple Icons](https://simpleicons.org/) (CC0); see
[assets/ICONS.md](assets/ICONS.md). [OpenUsage](https://github.com/robinebers/openusage)
was a helpful reference for the provider endpoints.

## License

[MIT](LICENSE)
