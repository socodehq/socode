//! `socode-catalog`: makes keys and roots, lints plugins and builds the
//! signed catalog. Used by the store repositories' CI and by the people who
//! hold root keys; the app does not ship it.

use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use socode_catalog as catalog;
use socode_plugins::catalog::types::Shelf;
use socode_plugins::catalog::{PublicKey, Root, signed};
use socode_plugins::{Error, Result};

const USAGE: &str = "usage: socode-catalog <command>
  keygen --out <file>               make a key pair; the private key goes to <file> (never overwritten)
  root --catalog <dir> --sign <private key file>... --root-key <public>... --catalog-key <public>...
       [--threshold N] [--root-days 365] [--catalog-days 90]
                                    write the next <dir>/roots/<serial>.json, signed by each --sign key
  lint <plugins dir> --shelf official|community
                                    check every plugin; prints all problems
  review <plugins dir> --base <plugins dir> --author <login> --changed <file> --listed <dir>
       --markdown <file>            check a community pull request; <file> has one changed path a line,
                                    <dir> the published index.json and plugins/<key>.json
  build <plugins dir> --shelf official|community --catalog <dir> --out <dir> --commit <sha>
       [--community <plugins dir> --community-commit <sha>]
       [--previous <dir>] [--reviewer <login>] [--counts <counts.json>]
                                    build and sign the catalog; the catalog key (what keygen wrote)
                                    comes from the environment variable SOCODE_CATALOG_KEY";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(value) => println!("{value:#}"),
        Err(error) if error.code == "usage" => {
            eprintln!("{}", error.message);
            std::process::exit(2);
        }
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}

/// Options may repeat; every option takes a value.
struct Args<'a> {
    positional: Vec<&'a str>,
    options: Vec<(&'a str, &'a str)>,
}

impl<'a> Args<'a> {
    fn parse(args: &'a [String], known: &[&str]) -> Result<Self> {
        let mut parsed = Self {
            positional: Vec::new(),
            options: Vec::new(),
        };
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            if !arg.starts_with("--") {
                parsed.positional.push(arg);
                continue;
            }
            // A mistyped option must not be ignored where keys are signed.
            if !known.contains(&arg.as_str()) {
                return Err(usage(&format!("unknown option {arg}")));
            }
            let value = args
                .next()
                .ok_or_else(|| usage(&format!("{arg} needs a value")))?;
            parsed.options.push((arg, value));
        }
        Ok(parsed)
    }

    fn all(&self, name: &str) -> Vec<&'a str> {
        self.options
            .iter()
            .filter(|(option, _)| *option == name)
            .map(|(_, value)| *value)
            .collect()
    }

    fn one(&self, name: &str) -> Option<&'a str> {
        self.all(name).last().copied()
    }

    fn need(&self, name: &str) -> Result<&'a str> {
        self.one(name)
            .ok_or_else(|| usage(&format!("{name} is missing")))
    }

    fn number(&self, name: &str, default: i64) -> Result<i64> {
        match self.one(name) {
            None => Ok(default),
            Some(text) => text
                .parse()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(|| usage(&format!("{name} is not a positive number"))),
        }
    }

    fn first(&self) -> Result<&'a str> {
        self.positional
            .first()
            .copied()
            .ok_or_else(|| usage("a folder is missing"))
    }

    fn shelf(&self) -> Result<Shelf> {
        match self.need("--shelf")? {
            "official" => Ok(Shelf::Official),
            "community" => Ok(Shelf::Community),
            other => Err(usage(&format!("unknown shelf \"{other}\""))),
        }
    }
}

fn usage(problem: &str) -> Error {
    Error::new("usage", format!("{problem}\n{USAGE}"))
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn run(args: &[String]) -> Result<Value> {
    let (command, rest) = args.split_first().ok_or_else(|| usage("no command"))?;
    match command.as_str() {
        "keygen" => keygen(&Args::parse(rest, &["--out"])?),
        "root" => root(&Args::parse(
            rest,
            &[
                "--catalog",
                "--sign",
                "--root-key",
                "--catalog-key",
                "--threshold",
                "--root-days",
                "--catalog-days",
            ],
        )?),
        "lint" => lint(&Args::parse(rest, &["--shelf"])?),
        "review" => review(&Args::parse(
            rest,
            &["--base", "--author", "--changed", "--listed", "--markdown"],
        )?),
        "build" => build(&Args::parse(
            rest,
            &[
                "--shelf",
                "--catalog",
                "--out",
                "--commit",
                "--community",
                "--community-commit",
                "--previous",
                "--reviewer",
                "--counts",
            ],
        )?),
        other => Err(usage(&format!("unknown command \"{other}\""))),
    }
}

fn write_new(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(|e| Error::io(path.display(), e))
}

fn keygen(args: &Args<'_>) -> Result<Value> {
    let out = Path::new(args.need("--out")?);
    let (private, public) = catalog::new_key()?;
    write_new(
        out,
        format!("{}\n", catalog::encode_private(&private)).as_bytes(),
        0o600,
    )?;
    Ok(json!({
        "privateKeyFile": out,
        "publicKey": public.to_base64(),
        "keyId": public.key_id(),
    }))
}

fn root(args: &Args<'_>) -> Result<Value> {
    let dir = Path::new(args.need("--catalog")?).join("roots");
    std::fs::create_dir_all(&dir).map_err(|e| Error::io(dir.display(), e))?;
    let mut serial = 0u64;
    while dir.join(format!("{}.json", serial + 1)).exists() {
        serial += 1;
    }
    let previous = match serial {
        0 => None,
        _ => {
            let path = dir.join(format!("{serial}.json"));
            let bytes = std::fs::read(&path).map_err(|e| Error::io(path.display(), e))?;
            Some(Root::parse(&signed::open(&bytes)?.payload)?)
        }
    };
    let publics = |name: &str| -> Result<Vec<PublicKey>> {
        args.all(name)
            .into_iter()
            .map(PublicKey::from_base64)
            .collect()
    };
    let signers = args
        .all("--sign")
        .into_iter()
        .map(|path| {
            let text = std::fs::read_to_string(path).map_err(|e| Error::io(path, e))?;
            catalog::decode_private(&text)
        })
        .collect::<Result<Vec<_>>>()?;
    let (serial, file) = catalog::make_root(&catalog::NewRoot {
        previous: previous.as_ref(),
        root_keys: &publics("--root-key")?,
        threshold: u32::try_from(args.number("--threshold", 1)?)
            .map_err(|_| usage("--threshold is too large"))?,
        catalog_keys: &publics("--catalog-key")?,
        root_days: args.number("--root-days", 365)?,
        catalog_days: args.number("--catalog-days", 90)?,
        signers: &signers,
        now: now(),
    })?;
    let path = dir.join(format!("{serial}.json"));
    write_new(&path, &file, 0o644)?;
    Ok(json!({ "root": path, "serial": serial }))
}

fn lint(args: &Args<'_>) -> Result<Value> {
    let sources = catalog::find(Path::new(args.first()?), args.shelf()?)?;
    let mut lines = Vec::new();
    for source in &sources {
        for problem in source.lint() {
            lines.push(format!("{}: {problem}", source.key));
        }
    }
    if lines.is_empty() {
        let keys: Vec<&str> = sources.iter().map(|s| s.key.as_str()).collect();
        return Ok(json!({ "ok": true, "plugins": keys }));
    }
    Err(Error::new("plugins_invalid", lines.join("\n")))
}

fn review(args: &Args<'_>) -> Result<Value> {
    let changed_file = args.need("--changed")?;
    let changed: Vec<String> = std::fs::read_to_string(changed_file)
        .map_err(|e| Error::io(changed_file, e))?
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();
    let review = catalog::review::review(&catalog::review::Request {
        plugins: Path::new(args.first()?),
        base: Path::new(args.need("--base")?),
        author: args.need("--author")?,
        changed: &changed,
        listed: Path::new(args.need("--listed")?),
    })?;
    let markdown = args.need("--markdown")?;
    std::fs::write(markdown, review.markdown()).map_err(|e| Error::io(markdown, e))?;
    if review.passed() {
        return serde_json::to_value(review).map_err(|e| Error::new("io", e.to_string()));
    }
    Err(Error::new("review_failed", review.markdown()))
}

fn build(args: &Args<'_>) -> Result<Value> {
    let key = std::env::var("SOCODE_CATALOG_KEY")
        .map_err(|_| usage("the environment variable SOCODE_CATALOG_KEY is missing"))?;
    let key = catalog::decode_private(&key)?;
    let dir = PathBuf::from(args.need("--catalog")?);
    let verified_file = dir.join("verified-publishers.json");
    let verified: Vec<String> = match std::fs::read(&verified_file) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| Error::invalid(format!("{}: {e}", verified_file.display())))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(Error::io(verified_file.display(), e)),
    };
    let counts: BTreeMap<String, catalog::Counts> = match args.one("--counts") {
        Some(path) => {
            let bytes = std::fs::read(path).map_err(|e| Error::io(path, e))?;
            let mut file: Value = serde_json::from_slice(&bytes)
                .map_err(|e| Error::invalid(format!("{path}: {e}")))?;
            serde_json::from_value(file["plugins"].take())
                .map_err(|e| Error::invalid(format!("{path}: {e}")))?
        }
        None => BTreeMap::new(),
    };
    let mut shelves = vec![catalog::ShelfSources {
        shelf: args.shelf()?,
        plugins: Path::new(args.first()?),
        commit: args.need("--commit")?,
    }];
    match (args.one("--community"), args.one("--community-commit")) {
        (None, None) => {}
        (Some(plugins), Some(commit)) if shelves[0].shelf == Shelf::Official => {
            shelves.push(catalog::ShelfSources {
                shelf: Shelf::Community,
                plugins: Path::new(plugins),
                commit,
            });
        }
        _ => {
            return Err(usage(
                "--community and --community-commit go together, beside --shelf official",
            ));
        }
    }
    let report = catalog::build(&catalog::Build {
        shelves: &shelves,
        catalog: &dir,
        previous: args.one("--previous").map(Path::new),
        out: Path::new(args.need("--out")?),
        key: &key,
        reviewer: args.one("--reviewer"),
        verified: &verified,
        counts: &counts,
        now: now(),
    })?;
    serde_json::to_value(report).map_err(|e| Error::new("io", e.to_string()))
}
