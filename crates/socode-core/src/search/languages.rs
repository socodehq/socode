//! Language definitions for filtering project content searches by file type.
//!
//! Covers every file-type language from [`crate::notes::LANGUAGES`] (with TSX
//! folded into TypeScript) plus Svelte. Matching is case-insensitive on the
//! file name only.
use super::project::mask_tokens;
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Language {
    pub id: &'static str,
    pub label: &'static str,
    /// Sample file name passed to the UI's file-type icon table.
    pub sample_file: &'static str,
    /// Lowercase extensions without the leading dot (e.g. `"ts"`, `"tsx"`).
    pub extensions: &'static [&'static str],
    /// Exact file names, matched case-insensitively (display casing kept for
    /// tooltips).
    pub names: &'static [&'static str],
    /// File name prefixes, matched case-insensitively (display casing kept for
    /// tooltips).
    pub prefixes: &'static [&'static str],
}

const fn ext_lang(
    id: &'static str,
    label: &'static str,
    sample_file: &'static str,
    extensions: &'static [&'static str],
) -> Language {
    Language {
        id,
        label,
        sample_file,
        extensions,
        names: &[],
        prefixes: &[],
    }
}

/// Supported languages in alphabetical order by label.
pub const LANGUAGES: &[Language] = &[
    Language {
        id: "env",
        label: ".env",
        sample_file: "a.env",
        extensions: &["env"],
        names: &[".env"],
        prefixes: &[".env."],
    },
    ext_lang("c", "C", "a.c", &["c", "h"]),
    ext_lang("csharp", "C#", "a.cs", &["cs", "csx"]),
    ext_lang(
        "cpp",
        "C++",
        "a.cpp",
        &["cpp", "cc", "cxx", "hpp", "hh", "hxx", "h"],
    ),
    ext_lang("css", "CSS", "a.css", &["css"]),
    ext_lang("dart", "Dart", "a.dart", &["dart"]),
    ext_lang("diff", "Diff", "a.diff", &["diff", "patch"]),
    Language {
        id: "dockerfile",
        label: "Dockerfile",
        sample_file: "Dockerfile",
        extensions: &["dockerfile"],
        names: &["Dockerfile"],
        prefixes: &["Dockerfile."],
    },
    ext_lang("go", "Go", "a.go", &["go"]),
    ext_lang("html", "HTML", "a.html", &["html", "htm"]),
    Language {
        id: "ini",
        label: "INI",
        sample_file: "a.ini",
        extensions: &["ini", "cfg", "properties"],
        names: &[".editorconfig", ".gitconfig"],
        prefixes: &[],
    },
    ext_lang("java", "Java", "a.java", &["java"]),
    ext_lang(
        "javascript",
        "JavaScript",
        "a.js",
        &["js", "jsx", "mjs", "cjs"],
    ),
    ext_lang("json", "JSON", "a.json", &["json", "jsonc", "json5"]),
    ext_lang("kotlin", "Kotlin", "a.kt", &["kt", "kts"]),
    ext_lang("less", "Less", "a.less", &["less"]),
    ext_lang("lua", "Lua", "a.lua", &["lua"]),
    ext_lang("markdown", "Markdown", "a.md", &["md", "mdx", "markdown"]),
    ext_lang("php", "PHP", "a.php", &["php", "phtml"]),
    ext_lang("plain", "Plain text", "a.txt", &["txt"]),
    ext_lang(
        "powershell",
        "PowerShell",
        "a.ps1",
        &["ps1", "psd1", "psm1"],
    ),
    ext_lang("python", "Python", "a.py", &["py", "pyi", "pyw"]),
    ext_lang("r", "R", "a.r", &["r"]),
    Language {
        id: "ruby",
        label: "Ruby",
        sample_file: "a.rb",
        extensions: &["rb", "rake", "gemspec"],
        names: &["Gemfile", "Rakefile"],
        prefixes: &[],
    },
    ext_lang("rust", "Rust", "a.rs", &["rs"]),
    ext_lang("scala", "Scala", "a.scala", &["scala", "sc"]),
    ext_lang("scss", "SCSS", "a.scss", &["scss", "sass"]),
    Language {
        id: "bash",
        label: "Shell script",
        sample_file: "a.sh",
        extensions: &["sh", "bash", "zsh"],
        names: &[".bashrc", ".bash_profile", ".zshrc", ".zprofile"],
        prefixes: &[],
    },
    ext_lang("sql", "SQL", "a.sql", &["sql"]),
    ext_lang("svelte", "Svelte", "a.svelte", &["svelte"]),
    ext_lang("swift", "Swift", "a.swift", &["swift"]),
    ext_lang("toml", "TOML", "a.toml", &["toml"]),
    ext_lang(
        "typescript",
        "TypeScript",
        "a.ts",
        &["ts", "tsx", "mts", "cts"],
    ),
    ext_lang("vue", "Vue", "a.vue", &["vue"]),
    ext_lang("xml", "XML", "a.xml", &["xml", "svg"]),
    ext_lang("yaml", "YAML", "a.yaml", &["yaml", "yml"]),
    ext_lang("zig", "Zig", "a.zig", &["zig"]),
];

fn starts_with_ignore_ascii_case(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

fn file_basename(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

fn file_extension(name: &str) -> Option<&str> {
    let (stem, ext) = name.rsplit_once('.')?;
    (!stem.is_empty() && !ext.is_empty()).then_some(ext)
}

struct CountIndex {
    by_ext: HashMap<&'static str, Vec<usize>>,
    by_name_or_prefix: Vec<usize>,
}

fn count_index() -> &'static CountIndex {
    static INDEX: LazyLock<CountIndex> = LazyLock::new(|| {
        let mut by_ext: HashMap<&'static str, Vec<usize>> = HashMap::new();
        let mut by_name_or_prefix = Vec::new();
        for (ix, language) in LANGUAGES.iter().enumerate() {
            for &ext in language.extensions {
                by_ext.entry(ext).or_default().push(ix);
            }
            if !language.names.is_empty() || !language.prefixes.is_empty() {
                by_name_or_prefix.push(ix);
            }
        }
        CountIndex {
            by_ext,
            by_name_or_prefix,
        }
    });
    &INDEX
}

impl Language {
    fn matches_name_or_prefix(&self, name: &str) -> bool {
        self.names
            .iter()
            .any(|exact| name.eq_ignore_ascii_case(exact))
            || self
                .prefixes
                .iter()
                .any(|prefix| starts_with_ignore_ascii_case(name, prefix))
    }

    /// Whether `name` (a file name or path) belongs to this language, ignoring
    /// ASCII letter case.
    pub fn matches_file_name(&self, name: &str) -> bool {
        let name = file_basename(name);
        self.matches_name_or_prefix(name)
            || file_extension(name).is_some_and(|ext| {
                self.extensions
                    .iter()
                    .any(|candidate| ext.eq_ignore_ascii_case(candidate))
            })
    }

    /// File-name patterns matched by this language, for file-mask editing.
    pub fn patterns(&self) -> Vec<String> {
        let mut out =
            Vec::with_capacity(self.names.len() + self.prefixes.len() + self.extensions.len());
        for &name in self.names {
            out.push(name.to_owned());
        }
        for &prefix in self.prefixes {
            out.push(format!("{prefix}*"));
        }
        for &ext in self.extensions {
            out.push(format!("*.{ext}"));
        }
        out
    }
}

/// Looks up a language by its stable id.
pub fn by_id(id: &str) -> Option<&'static Language> {
    LANGUAGES.iter().find(|language| language.id == id)
}

/// Counts files per language for `names`, keeping only languages with at least
/// one file, sorted most files first (table order on ties).
pub fn count_files<'a>(
    names: impl IntoIterator<Item = &'a str>,
) -> Vec<(&'static Language, usize)> {
    const { assert!(LANGUAGES.len() <= u64::BITS as usize) };
    let index = count_index();
    let mut counts = vec![0usize; LANGUAGES.len()];
    let mut lower_ext = String::new();
    for raw in names {
        let name = file_basename(raw);
        let mut matched: u64 = 0;
        if let Some(ext) = file_extension(name) {
            let key = if ext.bytes().any(|b| b.is_ascii_uppercase()) {
                lower_ext.clear();
                lower_ext.push_str(ext);
                lower_ext.make_ascii_lowercase();
                lower_ext.as_str()
            } else {
                ext
            };
            if let Some(langs) = index.by_ext.get(key) {
                for &ix in langs {
                    matched |= 1u64 << ix;
                }
            }
        }
        for &ix in &index.by_name_or_prefix {
            let bit = 1u64 << ix;
            if matched & bit == 0 && LANGUAGES[ix].matches_name_or_prefix(name) {
                matched |= bit;
            }
        }
        while matched != 0 {
            let ix = matched.trailing_zeros() as usize;
            counts[ix] += 1;
            matched &= matched - 1;
        }
    }
    let mut found: Vec<(&'static Language, usize)> = LANGUAGES
        .iter()
        .zip(counts)
        .filter(|(_, count)| *count > 0)
        .collect();
    found.sort_by_key(|a| std::cmp::Reverse(a.1));
    found
}

/// Whether every pattern of `language` is present in `mask`, ignoring case.
pub fn language_in_mask(language: &Language, mask: &str) -> bool {
    let tokens = mask_tokens(mask);
    let patterns = language.patterns();
    !patterns.is_empty()
        && patterns.iter().all(|pattern| {
            tokens
                .iter()
                .any(|token| token.eq_ignore_ascii_case(pattern))
        })
}

/// Adds `language`'s patterns to `mask` (comma-space separated), preserving
/// existing tokens in their order and avoiding case-insensitive duplicates.
pub fn add_language_to_mask(language: &Language, mask: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for token in mask_tokens(mask) {
        if !out
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(token))
        {
            out.push(token.to_owned());
        }
    }
    for pattern in language.patterns() {
        if !out
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&pattern))
        {
            out.push(pattern);
        }
    }
    out.join(", ")
}

/// Removes `language`'s patterns from `mask`, keeping any pattern that still
/// belongs to another language fully present in `mask` (such as `*.h` shared by
/// C and C++) and keeping hand-written masks in their order.
pub fn remove_language_from_mask(language: &Language, mask: &str) -> String {
    let protected: Vec<String> = LANGUAGES
        .iter()
        .filter(|other| other.id != language.id && language_in_mask(other, mask))
        .flat_map(|other| other.patterns())
        .collect();
    let remove: Vec<String> = language
        .patterns()
        .into_iter()
        .filter(|pattern| {
            !protected
                .iter()
                .any(|kept| kept.eq_ignore_ascii_case(pattern))
        })
        .collect();
    let mut out: Vec<String> = Vec::new();
    for token in mask_tokens(mask) {
        if remove.iter().any(|r| r.eq_ignore_ascii_case(token)) {
            continue;
        }
        if !out
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(token))
        {
            out.push(token.to_owned());
        }
    }
    out.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_every_notes_language_and_svelte_with_unique_ids() {
        let mut seen = std::collections::HashSet::new();
        for language in LANGUAGES {
            assert!(seen.insert(language.id), "duplicate id {}", language.id);
            assert!(!language.patterns().is_empty(), "empty {}", language.id);
        }
        for note in &crate::notes::LANGUAGES {
            if note.id == "tsx" {
                assert!(by_id("typescript").unwrap().matches_file_name("App.tsx"));
            } else {
                assert!(
                    by_id(note.id).is_some(),
                    "missing notes::LANGUAGES id {}",
                    note.id
                );
            }
        }
        assert!(by_id("svelte").unwrap().matches_file_name("App.svelte"));
    }

    #[test]
    fn matches_extensions_names_prefixes_and_case() {
        let ts = by_id("typescript").unwrap();
        for name in ["a.ts", "A.TSX", "mod.mts", "cfg.CTS", "src/types.d.ts"] {
            assert!(ts.matches_file_name(name), "{name}");
        }
        assert!(!ts.matches_file_name("a.js"));

        let js = by_id("javascript").unwrap();
        for name in ["a.js", "a.jsx", "a.mjs", "a.cjs", "APP.JSX"] {
            assert!(js.matches_file_name(name), "{name}");
        }

        let py = by_id("python").unwrap();
        for name in ["a.py", "a.pyi", "a.pyw", "MAIN.PY"] {
            assert!(py.matches_file_name(name), "{name}");
        }

        let yaml = by_id("yaml").unwrap();
        assert!(yaml.matches_file_name("ci.yaml"));
        assert!(yaml.matches_file_name("ci.YML"));

        // .h belongs to both C and C++.
        assert!(by_id("c").unwrap().matches_file_name("foo.h"));
        assert!(by_id("c").unwrap().matches_file_name("FOO.H"));
        assert!(by_id("cpp").unwrap().matches_file_name("foo.h"));
        assert!(by_id("cpp").unwrap().matches_file_name("foo.hpp"));
        assert!(!by_id("c").unwrap().matches_file_name("foo.cpp"));

        // Dockerfile by name, prefix and extension.
        let docker = by_id("dockerfile").unwrap();
        for name in [
            "Dockerfile",
            "dockerfile",
            "Dockerfile.dev",
            "app.dockerfile",
        ] {
            assert!(docker.matches_file_name(name), "{name}");
        }
        assert!(!docker.matches_file_name("dockerfile_notes.txt"));

        // .env by name, prefix and extension.
        let env = by_id("env").unwrap();
        for name in [".env", ".ENV", ".env.local", "dev.env"] {
            assert!(env.matches_file_name(name), "{name}");
        }
        assert!(!env.matches_file_name("env.txt"));
    }

    #[test]
    fn counts_and_mask_editing() {
        let counted = count_files(["a.rs", "b.rs", "c.py", "d.h", "unknown.xyz"]);
        assert_eq!(
            counted.iter().map(|(l, n)| (l.id, *n)).collect::<Vec<_>>(),
            [("rust", 2), ("c", 1), ("cpp", 1), ("python", 1)]
        );

        let js = by_id("javascript").unwrap();
        let c = by_id("c").unwrap();
        let cpp = by_id("cpp").unwrap();

        // Adding preserves hand-written masks and avoids duplicates.
        let m = add_language_to_mask(js, "*custom, *.JS");
        assert_eq!(m, "*custom, *.JS, *.jsx, *.mjs, *.cjs");
        assert!(language_in_mask(js, &m));
        assert_eq!(remove_language_from_mask(js, &m), "*custom");

        // C and C++ share *.h: removing one keeps *.h while the other is ticked.
        let both = add_language_to_mask(cpp, &add_language_to_mask(c, "*custom"));
        assert!(language_in_mask(c, &both) && language_in_mask(cpp, &both));
        let only_cpp = remove_language_from_mask(c, &both);
        assert!(!language_in_mask(c, &only_cpp) && language_in_mask(cpp, &only_cpp));
        assert_eq!(remove_language_from_mask(cpp, &only_cpp), "*custom");

        let only_c = remove_language_from_mask(cpp, &both);
        assert!(language_in_mask(c, &only_c) && !language_in_mask(cpp, &only_c));
        assert_eq!(remove_language_from_mask(c, &only_c), "*custom");
    }

    #[test]
    fn count_files_matches_matches_file_name_without_double_counting() {
        let names = [
            "MAIN.RS",
            "src/lib.rs",
            "App.JSX",
            "CI.YML",
            "foo.h",
            "FOO.H",
            "Dockerfile",
            "Dockerfile.dev",
            "Dockerfile.dockerfile",
            ".env",
            ".env.local",
            ".env.env",
            "dev.ENV",
            "Gemfile",
            ".bashrc",
            ".editorconfig",
            "Makefile",
            "README",
            "notes.unknown",
            ".gitignore",
            "trailing.",
        ];
        let mut expected: Vec<(&'static Language, usize)> = LANGUAGES
            .iter()
            .filter_map(|language| {
                let count = names
                    .iter()
                    .filter(|name| language.matches_file_name(name))
                    .count();
                (count > 0).then_some((language, count))
            })
            .collect();
        expected.sort_by_key(|a| std::cmp::Reverse(a.1));

        let actual = count_files(names);
        assert_eq!(actual, expected);
        // .env, .env.local, .env.env, dev.ENV = 4 (not 5 from .env.env matching prefix + ext).
        assert_eq!(
            actual.iter().find(|(l, _)| l.id == "env").map(|(_, n)| *n),
            Some(4)
        );
        // Dockerfile, Dockerfile.dev, Dockerfile.dockerfile = 3 (no double count).
        assert_eq!(
            actual
                .iter()
                .find(|(l, _)| l.id == "dockerfile")
                .map(|(_, n)| *n),
            Some(3)
        );
    }
}
