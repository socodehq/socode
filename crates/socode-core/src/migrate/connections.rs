//! The database connections of TablePlus and DBeaver, of the kinds SOCode
//! opens. Both keep passwords out of these files (the Keychain, an encrypted
//! file), so a connection with a user comes without its password.
use super::{json_file, Found};
use crate::db::source::{DataSource, DbKind, Tunnel, TunnelKind};
use crate::project_scan::{FoundDatabase, Missing};
use serde_json::Value;
use std::path::Path;

/// The SSH server a connection goes through.
struct Jump {
    host: String,
    port: Option<u16>,
    user: String,
    key: Option<String>,
}

/// The first local port given to a tunnel; each one after takes the next.
const FIRST_PORT: u16 = 15_500;

/// A connection as both apps describe one.
#[derive(Default)]
struct Saved {
    name: String,
    kind: DbKind,
    host: String,
    port: Option<u16>,
    database: String,
    user: String,
    jump: Option<Jump>,
    /// The app keeps the user elsewhere.
    user_hidden: bool,
}

impl Saved {
    fn found(self, origin: &str, taken: &mut u16) -> Option<FoundDatabase> {
        let fallback = if self.database.is_empty() {
            self.host.clone()
        } else {
            self.database.clone()
        };
        let name = Some(self.name.trim().to_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or(fallback);
        let mut source = DataSource::new_of(self.kind, name);
        source.database = self.database;
        source.user = self.user;
        let mut missing = Vec::new();
        if source.is_sqlite() {
            if source.database.is_empty() {
                return None;
            }
        } else {
            if !self.host.trim().is_empty() {
                source.host = self.host.trim().to_owned();
            }
            source.port = self.port.unwrap_or(source.port);
            if self.user_hidden && self.kind == DbKind::Postgres {
                missing.push(Missing::User);
            }
            if !source.user.is_empty() || !missing.is_empty() {
                missing.push(Missing::Password);
            }
            if let Some(jump) = self.jump {
                source.tunnel = Some(jump.tunnel(*taken, &source.host, source.port)?);
                source.host = "127.0.0.1".into();
                source.port = *taken;
                *taken += 1;
            }
        }
        Some(FoundDatabase {
            source,
            password: None,
            origin: origin.into(),
            missing,
        })
    }
}

impl Jump {
    fn tunnel(&self, local: u16, host: &str, port: u16) -> Option<Tunnel> {
        let quote = |text: &str| shlex::try_quote(text).ok().map(|text| text.into_owned());
        // A name that starts with a dash would be read as an option.
        if self.host.is_empty() || self.host.starts_with('-') || self.user.starts_with('-') {
            return None;
        }
        let mut command = String::from("ssh -N -o BatchMode=yes -o ExitOnForwardFailure=yes");
        if let Some(port) = self.port.filter(|port| *port != 22) {
            command.push_str(&format!(" -p {port}"));
        }
        if let Some(key) = &self.key {
            command.push_str(&format!(" -i {}", quote(key)?));
        }
        let forward = quote(&format!("{local}:{host}:{port}"))?;
        let server = match self.user.as_str() {
            "" => self.host.clone(),
            user => format!("{user}@{}", self.host),
        };
        command.push_str(&format!(" -L {forward} {}", quote(&server)?));
        Some(Tunnel {
            kind: TunnelKind::Custom,
            command,
            ..Tunnel::default()
        })
    }
}

fn kind(name: &str) -> Option<DbKind> {
    let name = name.to_lowercase();
    Some(match name.as_str() {
        "postgresql" | "postgres" | "pgsql" => DbKind::Postgres,
        "sqlite" | "sqlite3" => DbKind::Sqlite,
        "mongo" | "mongodb" => DbKind::MongoDb,
        "redis" => DbKind::Redis,
        _ => return None,
    })
}

pub(super) fn tableplus(place: &Path) -> Found {
    let Ok(plist::Value::Array(list)) =
        plist::Value::from_file(place.join("Data/Connections.plist"))
    else {
        return Found::default();
    };
    let mut taken = FIRST_PORT;
    let databases = (list.iter())
        .filter_map(|entry| {
            let entry = entry.as_dictionary()?;
            // A number is kept as text, and a switch as either.
            let text = |key: &str| match entry.get(key) {
                Some(plist::Value::String(text)) => text.trim().to_owned(),
                Some(plist::Value::Integer(number)) => number.to_string(),
                _ => String::new(),
            };
            let on = |key: &str| {
                (entry.get(key)).is_some_and(|value| {
                    value.as_boolean() == Some(true) || value.as_signed_integer() == Some(1)
                })
            };
            let kind = kind(&text("Driver"))?;
            let file = Some(text("DatabasePath")).filter(|path| !path.is_empty());
            Saved {
                name: text("ConnectionName"),
                kind,
                host: text("DatabaseHost"),
                port: text("DatabasePort").parse().ok(),
                database: match kind {
                    DbKind::Sqlite => file.unwrap_or_else(|| text("DatabaseHost")),
                    _ => text("DatabaseName"),
                },
                user: text("DatabaseUser"),
                jump: on("isOverSSH").then(|| Jump {
                    host: text("ServerAddress"),
                    port: text("ServerPort").parse().ok(),
                    user: text("ServerUser"),
                    // A bare file name says nothing of where the key is.
                    key: Some(text("ServerPrivateKeyName"))
                        .filter(|key| on("isUsePrivateKey") && key.starts_with(['/', '~'])),
                }),
                user_hidden: false,
            }
            .found("TablePlus", &mut taken)
        })
        .collect();
    Found {
        databases,
        ..Found::default()
    }
}

/// DBeaver has workspaces of projects, each with its list of connections.
pub(super) fn dbeaver(place: &Path) -> Found {
    let folders = |path: &Path| {
        let mut folders: Vec<_> = (std::fs::read_dir(path).into_iter().flatten().flatten())
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        folders.sort();
        folders
    };
    let mut taken = FIRST_PORT + 200;
    let mut databases = Vec::new();
    for project in folders(place).iter().flat_map(|space| folders(space)) {
        let Some(list) = json_file(&project.join(".dbeaver/data-sources.json")) else {
            continue;
        };
        for entry in list["connections"].as_object().into_iter().flatten() {
            databases.extend(dbeaver_connection(entry.1, &mut taken));
        }
    }
    Found {
        databases,
        ..Found::default()
    }
}

fn dbeaver_connection(entry: &Value, taken: &mut u16) -> Option<FoundDatabase> {
    let text = |value: &Value| match value {
        Value::String(text) => text.trim().to_owned(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    };
    let driver = entry["provider"].as_str()?;
    // Every other database is one JDBC provider, told apart by its driver.
    let kind = kind(driver).or_else(|| {
        let driver = entry["driver"].as_str()?;
        (driver.starts_with("sqlite")).then_some(DbKind::Sqlite)
    })?;
    let about = &entry["configuration"];
    let ssh = &about["handlers"]["ssh_tunnel"];
    let at = &ssh["properties"];
    let user = text(&about["user"]);
    Saved {
        name: text(&entry["name"]),
        kind,
        host: text(&about["host"]),
        port: text(&about["port"]).parse().ok(),
        database: text(&about["database"]),
        user_hidden: user.is_empty(),
        user,
        jump: (ssh["enabled"] == true).then(|| Jump {
            host: text(&at["host"]),
            port: text(&at["port"]).parse().ok(),
            user: text(&ssh["user"]),
            key: Some(text(&at["keyPath"])).filter(|key| !key.is_empty()),
        }),
    }
    .found("DBeaver", taken)
}
