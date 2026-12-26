//! Where the assistants keep their lists of servers. The same on Windows, under the user's folder.

use std::path::PathBuf;

use super::Client;
use crate::install::Install;

pub struct Places {
    home: PathBuf,
    /// `CLAUDE_CONFIG_DIR`.
    claude: Option<PathBuf>,
    /// `CODEX_HOME`.
    codex: Option<PathBuf>,
}

impl Places {
    pub fn of(install: &Install) -> Self {
        // Only the app on Windows works with the player's own files. Tests, and development on other systems, have a home
        // of their own in the sample install, as they have for %LOCALAPPDATA%.
        if cfg!(any(test, not(windows))) {
            return Self::at(install.local().to_owned());
        }
        let named = |name| std::env::var_os(name).filter(|value| !value.is_empty());
        Self {
            home: std::env::home_dir().unwrap_or_default(),
            claude: named("CLAUDE_CONFIG_DIR").map(PathBuf::from),
            codex: named("CODEX_HOME").map(PathBuf::from),
        }
    }

    pub fn at(home: PathBuf) -> Self {
        Self {
            home,
            claude: None,
            codex: None,
        }
    }

    #[cfg(test)]
    pub fn moved(claude: PathBuf, codex: PathBuf) -> Self {
        Self {
            home: PathBuf::new(),
            claude: Some(claude),
            codex: Some(codex),
        }
    }

    /// The assistant's own folder. Claude Code has its list beside it, unless the folder was moved.
    fn folder(&self, client: Client) -> PathBuf {
        let (own, name) = match client {
            Client::Claude => (&self.claude, ".claude"),
            Client::Codex => (&self.codex, ".codex"),
        };
        own.clone().unwrap_or_else(|| self.home.join(name))
    }

    pub fn file(&self, client: Client) -> PathBuf {
        let folder = self.folder(client);
        match client {
            Client::Codex => folder.join("config.toml"),
            Client::Claude => {
                // The name of early versions. Claude Code goes on using it where it is.
                let old = folder.join(".config.json");
                if old.is_file() {
                    return old;
                }
                let folder = self.claude.as_ref().unwrap_or(&self.home);
                folder.join(".claude.json")
            }
        }
    }

    /// Whether the assistant was ever used here. Its first start makes these, however it was installed, so its program
    /// need not be looked for.
    pub fn has(&self, client: Client) -> bool {
        match client {
            // Other programs make the folder too. A file made here would keep Claude Code from offering its backup.
            Client::Claude => self.file(client).is_file(),
            // The file comes with the first setting.
            Client::Codex => self.folder(client).is_dir(),
        }
    }
}
