<p align="center"><img src="assets/icon.png" width="128" alt="fumes icon"></p>

# fumes

**Know when you're running on fumes.** fumes is a native macOS menu bar app that
shows how much of your Claude Code, Codex, and OpenCode Go usage is left, so a
limit never catches you mid-task.

<p align="center">
  <img src="assets/screenshots/demo.gif" width="366" alt="The fumes popover switching between three Claude accounts and Codex. The Work account's session climbs from 62% to 94%, turns red, and fumes estimates it runs out in about fifteen minutes.">
</p>

- Every Claude Code account side by side, each with its own session and weekly
  usage, plus Codex and OpenCode Go
- A popover with pace and reset countdowns, and an estimate of when you'll run
  out if you keep going at the current rate
- Alerts at 80% and 95%, once per reset cycle
- A weekly pace warning: once a week, when your current rate would use up the
  week more than 12 hours before it resets. The weekly number in the menu bar
  turns orange for as long as you are on that course
- Weekly use by day for the last seven days, so you can see which days ate
  the week
- A command line for scripts and agents: the latest readings as JSON, and the
  Claude account with the most room
- Native AppKit and Rust: a single small binary, no Electron, no background
  helpers, about 25 MB of memory after days of running and no CPU while idle

## Is fumes for you?

There are other good usage meters. fumes is the small one:

- It has nothing to sign in to. It reuses the logins your CLIs already have.
- It sends nothing anywhere except your own usage requests: no telemetry, no
  crash reports, no update checks.
- It covers three providers and runs on macOS only. If you need more
  providers, [OpenUsage](https://github.com/robinebers/openusage) supports
  many more.

## Install

With [Homebrew](https://brew.sh/):

```sh
brew install --cask dbuwono/tap/fumes
```

Or **[download fumes for macOS](https://github.com/dbuwono/fumes/releases/latest/download/fumes.dmg)**
(macOS 13 or later, Apple silicon and Intel), open the disk image, and drag
**fumes** to Applications. Release notes for every
version are on the [releases page](https://github.com/dbuwono/fumes/releases).

To start fumes when you log in, open the popover and click **Open at Login**.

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

## Command line

The app binary also answers from the terminal. Homebrew puts it on your path
as `fumes`; otherwise it is at `/Applications/fumes.app/Contents/MacOS/fumes`.

```sh
fumes --json   # the latest readings of every account
fumes best     # config directory of the Claude account with the most room
```

Both print what the running app last read and make no requests of their own.
`fumes best` skips accounts that are nearly full and then picks the one with
the least of its week used, so you can start Claude Code where there is room:

```sh
CLAUDE_CONFIG_DIR="$(fumes best)" claude
```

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
bar. Restart fumes after editing the file. If the file has a mistake, fumes
tells you what is wrong when it opens.

## Privacy

fumes has no telemetry and no server of its own.

- It reads your existing CLI credentials from the macOS Keychain (through the
  system `security` tool) or the CLIs' own files, and sends each one only to
  its own provider: `api.anthropic.com`, `chatgpt.com`, or `opencode.ai`.
- It never refreshes, changes, or saves a credential. When a token expires,
  fumes asks you to run the CLI again.
- It asks each provider for usage every five minutes, or when you press ⌘R,
  and identifies itself as `fumes/<version>`.
- It keeps recent usage readings and alert history in
  `~/Library/Application Support/fumes/state.json`.

The usage endpoints fumes calls are not public APIs. They can change without
notice, and a provider update may break a meter until fumes catches up.

## Contributing

Issues and pull requests are welcome, including new providers. See [CONTRIBUTING.md](CONTRIBUTING.md)
for how to build, test, and run fumes with sample data.

## Credits

Provider logos come from [Simple Icons](https://simpleicons.org/) (CC0); see
[assets/ICONS.md](assets/ICONS.md). [OpenUsage](https://github.com/robinebers/openusage)
was a helpful reference for the provider endpoints.

## License

[MIT](LICENSE)
