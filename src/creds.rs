use std::{
    collections::HashMap,
    fs,
    path::Path,
    process::{Command, Stdio},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use objc2::rc::autoreleasepool;
use objc2_foundation::NSString;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::config::{ClaudeAccount, Config};

const CLAUDE_SERVICE: &str = "Claude Code-credentials";
const EXPIRY_MARGIN_MS: i64 = 10 * 60 * 1_000;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Source {
    Claude(usize),
    Codex,
    OpenCode,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Claude,
    Codex,
    OpenCode,
}

impl Provider {
    pub const ALL: [Self; 3] = [Self::Claude, Self::Codex, Self::OpenCode];

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::OpenCode => "OpenCode",
        }
    }
}

impl Source {
    pub fn provider(self) -> Provider {
        match self {
            Self::Claude(_) => Provider::Claude,
            Self::Codex => Provider::Codex,
            Self::OpenCode => Provider::OpenCode,
        }
    }
}

pub struct Credential {
    pub access_token: String,
    pub account_id: Option<String>,
    pub note: Option<&'static str>,
    expires_at_ms: Option<i64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CredentialError {
    Missing,
    Expired,
}

#[derive(Default)]
pub struct Cache(HashMap<Source, Credential>);

impl Cache {
    pub fn get(
        &mut self,
        config: &Config,
        source: Source,
        now_ms: i64,
    ) -> Result<&Credential, CredentialError> {
        if self.0.get(&source).is_none_or(|credential| {
            credential
                .expires_at_ms
                .is_some_and(|expiry| expiry <= now_ms.saturating_add(EXPIRY_MARGIN_MS))
        }) {
            self.invalidate(source);
            let credential = read(config, source).ok_or(CredentialError::Missing)?;
            self.0.insert(source, credential);
        }

        let credential = &self.0[&source];
        if credential
            .expires_at_ms
            .is_some_and(|expiry| expiry <= now_ms)
        {
            return Err(CredentialError::Expired);
        }
        Ok(credential)
    }

    pub fn invalidate(&mut self, source: Source) {
        self.0.remove(&source);
    }
}

fn read(config: &Config, source: Source) -> Option<Credential> {
    match source {
        Source::Claude(index) => claude(config, config.claude_accounts.get(index)?),
        Source::Codex => {
            let override_file = config.codex_home.as_ref().map(|dir| dir.join("auth.json"));
            override_file
                .into_iter()
                .chain([
                    config.home.join(".codex/auth.json"),
                    config.home.join(".config/codex/auth.json"),
                ])
                .find_map(|path| read_json(&path).and_then(|json| parse_codex(&json)))
        }
        Source::OpenCode => {
            let json = read_json(&config.home.join(".local/share/opencode/auth.json"))?;
            Some(Credential {
                access_token: header_value(&json["opencode-go"]["key"])?,
                account_id: None,
                note: None,
                expires_at_ms: None,
            })
        }
    }
}

fn claude(config: &Config, account: &ClaudeAccount) -> Option<Credential> {
    let dir = config.claude_dir(account);
    if config.keychain {
        for service in claude_services(&config.home, &account.config_dir, &dir) {
            if let Some(credential) =
                keychain_value(&service).and_then(|value| parse_claude(&value))
            {
                return Some(credential);
            }
        }
    }
    read_json(&dir.join(".credentials.json")).and_then(|json| parse_claude(&json))
}

fn claude_services(home: &Path, written: &str, absolute: &Path) -> Vec<String> {
    if absolute == home.join(".claude") {
        return vec![CLAUDE_SERVICE.into()];
    }

    let mut services = vec![claude_service(written)];
    if let Some(path) = absolute.to_str() {
        let absolute_service = claude_service(path);
        if absolute_service != services[0] {
            services.push(absolute_service);
        }
    }
    services
}

fn claude_service(dir: &str) -> String {
    let normalized = autoreleasepool(|_| {
        NSString::from_str(dir)
            .precomposedStringWithCanonicalMapping()
            .to_string()
    });
    let digest = Sha256::digest(normalized.as_bytes());
    format!("{CLAUDE_SERVICE}-{}", hex::encode(&digest[..4]))
}

fn keychain_value(service: &str) -> Option<Value> {
    let output = Command::new("/usr/bin/security")
        .args(["find-generic-password", "-s", service, "-w"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| decode_keychain(&output.stdout))?
}

fn decode_keychain(value: &[u8]) -> Option<Value> {
    serde_json::from_slice(value).ok().or_else(|| {
        let hex = std::str::from_utf8(value).ok()?.trim();
        serde_json::from_slice(&hex::decode(hex).ok()?).ok()
    })
}

fn parse_claude(json: &Value) -> Option<Credential> {
    let oauth = &json["claudeAiOauth"];
    let note = match (
        oauth["subscriptionType"].as_str(),
        oauth["rateLimitTier"].as_str(),
    ) {
        (Some("max"), Some("default_claude_max_5x")) => Some("Max 5x"),
        (Some("max"), Some("default_claude_max_20x")) => Some("Max 20x"),
        (Some("max"), _) => Some("Max"),
        (Some("pro"), _) => Some("Pro"),
        (Some("team"), _) => Some("Team"),
        (Some("enterprise"), _) => Some("Enterprise"),
        _ => None,
    };
    Some(Credential {
        access_token: header_value(&oauth["accessToken"])?,
        account_id: None,
        note,
        expires_at_ms: oauth["expiresAt"].as_i64(),
    })
}

fn parse_codex(json: &Value) -> Option<Credential> {
    let tokens = &json["tokens"];
    let access_token = header_value(&tokens["access_token"])?;
    Some(Credential {
        expires_at_ms: jwt_expiry_ms(&access_token),
        access_token,
        account_id: header_value(&tokens["account_id"]),
        note: None,
    })
}

fn jwt_expiry_ms(token: &str) -> Option<i64> {
    let mut parts = token.split('.');
    let (_, payload, _) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }

    let data = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let claims: Value = serde_json::from_slice(&data).ok()?;
    claims["exp"].as_i64()?.checked_mul(1_000)
}

fn header_value(value: &Value) -> Option<String> {
    let value = value.as_str()?;
    (!value.is_empty() && value.bytes().all(|byte| byte.is_ascii_graphic()))
        .then(|| value.to_owned())
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_plain_and_hex_encoded_keychain_fixtures() {
        let data = include_bytes!("../tests/fixtures/home/.claude/.credentials.json");
        let encoded = format!("{}\n", hex::encode(data));
        for value in [data.as_slice(), encoded.as_bytes()] {
            let credential = parse_claude(&decode_keychain(value).unwrap()).unwrap();
            assert_eq!(credential.expires_at_ms, Some(2_000_000_000_000));
            assert_eq!(credential.note, Some("Max 5x"));
        }
        assert!(decode_keychain(b"invalid hex").is_none());
    }

    #[test]
    fn default_and_custom_services_use_their_own_names() {
        let home = Path::new("/fake-home");
        assert_eq!(
            claude_services(home, "~/.claude", &home.join(".claude")),
            [CLAUDE_SERVICE]
        );
        let names = claude_services(home, "~/.claude-work", &home.join(".claude-work"));
        assert_eq!(
            names,
            [
                claude_service("~/.claude-work"),
                claude_service("/fake-home/.claude-work"),
            ]
        );
        assert_eq!(
            claude_service("/fake-home/café"),
            claude_service("/fake-home/cafe\u{301}")
        );
    }

    #[test]
    fn decodes_only_jwt_payload_for_expiry() {
        let payload = URL_SAFE_NO_PAD.encode(br#"{"exp":2000000000}"#);
        let token = format!("FAKE_HEADER.{payload}.FAKE_SIGNATURE");
        assert_eq!(jwt_expiry_ms(&token), Some(2_000_000_000_000));
        assert!(jwt_expiry_ms("FAKE_NON_JWT").is_none());
    }
}
