use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::creds::Provider;

#[derive(Deserialize)]
pub struct ClaudeAccount {
    pub label: String,
    pub config_dir: String,
}

pub struct Config {
    pub claude_accounts: Vec<ClaudeAccount>,
    pub menubar: Vec<Provider>,
    pub notifications: bool,
    pub(crate) home: PathBuf,
    pub(crate) codex_home: Option<PathBuf>,
    pub(crate) keychain: bool,
    state_path: PathBuf,
}

#[derive(Default, Deserialize)]
struct FileConfig {
    claude: Option<Vec<ClaudeAccount>>,
    menubar: Option<Vec<Provider>>,
    notifications: Option<bool>,
}

impl Config {
    pub fn load() -> io::Result<Self> {
        if let Some(home) = env::var_os("FUMES_HOME").filter(|value| !value.is_empty()) {
            return Self::load_at(Path::new(&home), false, None, true);
        }

        let home = env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "home directory unavailable"))?;
        let codex_home = env::var_os("CODEX_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        Self::from_home(Path::new(&home), true, codex_home)
    }

    pub fn from_home(home: &Path, keychain: bool, codex_home: Option<PathBuf>) -> io::Result<Self> {
        Self::load_at(home, keychain, codex_home, false)
    }

    fn load_at(
        home: &Path,
        keychain: bool,
        codex_home: Option<PathBuf>,
        override_home: bool,
    ) -> io::Result<Self> {
        let home = std::path::absolute(home)?;
        let config_path = local_path(&home, ".config/fumes/config.toml", override_home)?;
        let state_path = local_path(
            &home,
            "Library/Application Support/fumes/state.json",
            override_home,
        )?;

        let file: FileConfig = match fs::read_to_string(&config_path) {
            Ok(contents) => {
                toml::from_str(&contents).map_err(|error| invalid_config(error.message()))?
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => FileConfig::default(),
            Err(error) => return Err(error),
        };
        let claude_accounts = file.claude.unwrap_or_else(|| {
            vec![ClaudeAccount {
                label: "Claude".into(),
                config_dir: "~/.claude".into(),
            }]
        });
        if claude_accounts
            .iter()
            .any(|account| account.label.trim().is_empty() || account.config_dir.trim().is_empty())
        {
            return Err(invalid_config(
                "every [[claude]] entry needs a label and a config_dir",
            ));
        }

        Ok(Self {
            claude_accounts,
            menubar: file
                .menubar
                .unwrap_or_else(|| vec![Provider::Claude, Provider::Codex]),
            notifications: file.notifications.unwrap_or(true),
            home,
            codex_home,
            keychain,
            state_path,
        })
    }

    pub fn claude_dir(&self, account: &ClaudeAccount) -> PathBuf {
        if account.config_dir == "~" {
            return self.home.clone();
        }
        self.home.join(
            account
                .config_dir
                .strip_prefix("~/")
                .unwrap_or(&account.config_dir),
        )
    }

    pub fn state_path(&self) -> &Path {
        &self.state_path
    }
}

fn local_path(home: &Path, default: &str, override_home: bool) -> io::Result<PathBuf> {
    let standard = home.join(default);
    if !override_home {
        return Ok(standard);
    }
    let direct = home.join(standard.file_name().expect("config or state filename"));
    if direct.try_exists()? || !standard.try_exists()? {
        Ok(direct)
    } else {
        Ok(standard)
    }
}

fn invalid_config(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.to_owned())
}
