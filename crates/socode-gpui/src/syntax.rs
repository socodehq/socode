//! AgentMarkdown's existing Shiki Dark+ palette applied to native text runs.
use std::{ops::Range, sync::OnceLock};
use syntect::{
    easy::HighlightLines,
    highlighting::{Color, FontStyle, StyleModifier, Theme, ThemeItem},
    parsing::SyntaxSet,
    util::LinesWithEndings,
};
pub(crate) struct HighlightRequest<'a> {
    pub source: &'a str,
    pub path: Option<&'a str>,
    pub fence_tag: Option<&'a str>,
}
pub(crate) struct HighlightSpan {
    pub range: Range<usize>,
    pub color: u32,
}
pub(crate) struct HighlightedDocument {
    pub lines: Vec<Vec<HighlightSpan>>,
}
fn color(value: &str) -> Option<Color> {
    let value = value.strip_prefix('#')?;
    let rgb = u32::from_str_radix(value, 16).ok()?;
    Some(Color {
        r: (rgb >> 16) as u8,
        g: (rgb >> 8) as u8,
        b: rgb as u8,
        a: 255,
    })
}
fn theme() -> &'static Theme {
    static THEME: OnceLock<Theme> = OnceLock::new();
    THEME.get_or_init(|| {
        let data: serde_json::Value =
            serde_json::from_str(include_str!("../assets/dark-plus.json")).unwrap();
        let mut theme = Theme::default();
        theme.settings.foreground = color("#D4D4D4");
        for token in data["tokenColors"].as_array().into_iter().flatten() {
            let scopes: Vec<_> = if let Some(s) = token["scope"].as_str() {
                vec![s]
            } else {
                token["scope"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|s| s.as_str())
                    .collect()
            };
            for scope in scopes {
                if let Ok(scope) = scope.parse() {
                    let mut font = FontStyle::empty();
                    let font_style = token["settings"]["fontStyle"].as_str().unwrap_or("");
                    if font_style.contains("italic") {
                        font |= FontStyle::ITALIC;
                    }
                    if font_style.contains("bold") {
                        font |= FontStyle::BOLD;
                    }
                    theme.scopes.push(ThemeItem {
                        scope,
                        style: StyleModifier {
                            foreground: token["settings"]["foreground"].as_str().and_then(color),
                            font_style: (!font.is_empty()).then_some(font),
                            ..Default::default()
                        },
                    });
                }
            }
        }
        theme
    })
}
/// The app theme's syntax groups (`SYNTAX_KEYS` in theme.rs, as
/// `theme::syntax_color` names them) and the TextMate scopes each one
/// colours, following the editor's groups in editorLanguage.ts.
const KIND_SCOPES: [(&str, &str); 11] = [
    (
        "var(--syntax-keyword)",
        "keyword, storage, constant.language, variable.language",
    ),
    (
        "var(--syntax-callable)",
        "entity.name.function, support.function, variable.function, entity.name.label, \
         entity.name.macro, support.macro",
    ),
    ("var(--syntax-string)", "string, constant.character"),
    (
        "var(--syntax-type)",
        "entity.name.type, entity.name.class, entity.name.struct, entity.name.enum, \
         entity.name.trait, entity.name.interface, entity.name.namespace, \
         entity.other.inherited-class, support.type, support.class",
    ),
    ("var(--syntax-tag)", "entity.name.tag"),
    ("var(--syntax-number)", "constant.numeric"),
    ("var(--syntax-comment)", "comment"),
    (
        "var(--syntax-property)",
        "entity.other.attribute-name, support.type.property-name, meta.object-literal.key, \
         meta.mapping.key string, variable.other.member",
    ),
    (
        "var(--syntax-meta)",
        "meta.preprocessor, meta.annotation, variable.annotation, meta.tag.preprocessor, \
         meta.tag.sgml, meta.diff.header, meta.diff.range",
    ),
    ("var(--syntax-invalid)", "invalid"),
    (
        "var(--color-markdown-heading)",
        "markup.heading, entity.name.section",
    ),
];
/// Scopes inside a coloured one that keep the default text colour, as the
/// editor leaves operators uncoloured. Word operators stay keywords.
const PLAIN_SCOPES: &str = "keyword.operator";
const WORD_OPERATOR_SCOPES: &str = "keyword.operator.word, keyword.operator.new, \
     keyword.operator.expression, keyword.operator.cast, keyword.operator.sizeof, \
     keyword.operator.instanceof, keyword.operator.logical.python, keyword.operator.wordlike";

/// A theme whose red channel is 1 + an index into `KIND_SCOPES`, and 0 for
/// text of no group: syntect picks the scope, the caller picks the colour.
fn kind_theme() -> &'static Theme {
    static THEME: OnceLock<Theme> = OnceLock::new();
    THEME.get_or_init(|| {
        let index = |index: usize| Color {
            r: index as u8,
            g: 0,
            b: 0,
            a: 255,
        };
        let mut theme = Theme::default();
        theme.settings.foreground = Some(index(0));
        let mut item = |scopes: &str, color: Color| {
            if let Ok(scope) = scopes.parse() {
                theme.scopes.push(ThemeItem {
                    scope,
                    style: StyleModifier {
                        foreground: Some(color),
                        ..Default::default()
                    },
                });
            }
        };
        for (at, (_, scopes)) in KIND_SCOPES.iter().enumerate() {
            item(scopes, index(at + 1));
        }
        item(PLAIN_SCOPES, index(0));
        item(WORD_OPERATOR_SCOPES, index(1));
        theme
    })
}

/// A span of one line and the syntax group that colours it, a name
/// `theme::syntax_color` resolves when the line is painted.
pub(crate) struct KindSpan {
    pub range: Range<usize>,
    pub kind: &'static str,
}

/// `source` by syntax group instead of by colour, a line at a time, for
/// views that follow the app theme. Text of no group gets no span.
pub(crate) fn kinds(source: &str, path: Option<&str>) -> Result<Vec<Vec<KindSpan>>, ()> {
    let mut highlighter = LineHighlighter::with_theme(path, None, kind_theme());
    let mut lines = Vec::new();
    for line in LinesWithEndings::from(source) {
        let mut spans: Vec<KindSpan> = Vec::new();
        for span in highlighter.line(line)? {
            let Some(&(kind, _)) = ((span.color >> 16) as usize)
                .checked_sub(1)
                .and_then(|index| KIND_SCOPES.get(index))
            else {
                continue;
            };
            match spans.last_mut() {
                Some(last) if last.kind == kind && last.range.end == span.range.start => {
                    last.range.end = span.range.end;
                }
                _ => spans.push(KindSpan {
                    range: span.range,
                    kind,
                }),
            }
        }
        lines.push(spans);
    }
    Ok(lines)
}

fn syntaxes() -> &'static SyntaxSet {
    static SYNTAX: OnceLock<SyntaxSet> = OnceLock::new();
    SYNTAX.get_or_init(SyntaxSet::load_defaults_newlines)
}

/// Highlights a document a line at a time, carrying the grammar's state from
/// line to line, so a long file can be coloured in pieces exactly as whole.
pub(crate) struct LineHighlighter {
    inner: HighlightLines<'static>,
}
impl LineHighlighter {
    pub(crate) fn new(path: Option<&str>, fence_tag: Option<&str>) -> Self {
        Self::with_theme(path, fence_tag, theme())
    }
    fn with_theme(path: Option<&str>, fence_tag: Option<&str>, theme: &'static Theme) -> Self {
        let syntax = syntaxes();
        let language = fence_tag.or(path).unwrap_or("");
        let ext = match language {
            "rust" => "rs",
            "javascript" => "js",
            "typescript" | "tsx" => "ts",
            "python" => "py",
            "bash" | "shell" => "sh",
            "markdown" => "md",
            other => other,
        };
        let definition = syntax
            .find_syntax_by_extension(ext)
            .or_else(|| syntax.find_syntax_by_token(language))
            .or_else(|| {
                matches!(ext, "ts" | "tsx" | "jsx")
                    .then(|| syntax.find_syntax_by_extension("js"))
                    .flatten()
            })
            .unwrap_or_else(|| syntax.find_syntax_plain_text());
        Self {
            inner: HighlightLines::new(definition, theme),
        }
    }
    /// One line, with or without its line ending; spans cover its text only.
    pub(crate) fn line(&mut self, line: &str) -> Result<Vec<HighlightSpan>, ()> {
        let owned;
        let line = if line.ends_with('\n') {
            line
        } else {
            owned = format!("{line}\n");
            &owned
        };
        let text_end = line.trim_end_matches(['\n', '\r']).len();
        let mut spans = Vec::new();
        let mut offset = 0;
        for (style, text) in self
            .inner
            .highlight_line(line, syntaxes())
            .map_err(|_| ())?
        {
            let end = (offset + text.len()).min(text_end);
            if offset < end {
                spans.push(HighlightSpan {
                    range: offset..end,
                    color: (u32::from(style.foreground.r) << 16)
                        | (u32::from(style.foreground.g) << 8)
                        | u32::from(style.foreground.b),
                });
            }
            offset += text.len();
        }
        Ok(spans)
    }
}

pub(crate) fn highlight(request: HighlightRequest<'_>) -> Result<HighlightedDocument, ()> {
    if request.source.len() > 500_000 {
        return Err(());
    }
    let mut highlighter = LineHighlighter::new(request.path, request.fence_tag);
    let mut lines = Vec::new();
    for line in LinesWithEndings::from(request.source) {
        lines.push(highlighter.line(line)?);
    }
    Ok(HighlightedDocument { lines })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind_of(source: &str, extension: &str, word: &str) -> Option<&'static str> {
        let lines = kinds(source, Some(extension)).unwrap();
        let (row, line) = source
            .lines()
            .enumerate()
            .find(|(_, line)| line.contains(word))
            .unwrap();
        let start = line.find(word).unwrap();
        lines[row]
            .iter()
            .find(|span| span.range.start <= start && start + word.len() <= span.range.end)
            .map(|span| span.kind)
    }

    #[test]
    fn scopes_map_onto_the_themes_syntax_groups() {
        let sql = "-- total\nSELECT name FROM users WHERE id = 42 AND city = 'Ankara';\n";
        assert_eq!(
            kind_of(sql, "sql", "-- total"),
            Some("var(--syntax-comment)")
        );
        assert_eq!(kind_of(sql, "sql", "SELECT"), Some("var(--syntax-keyword)"));
        assert_eq!(kind_of(sql, "sql", "42"), Some("var(--syntax-number)"));
        assert_eq!(
            kind_of(sql, "sql", "'Ankara'"),
            Some("var(--syntax-string)")
        );
        // Names and operators keep the text colour, as in the editor.
        assert_eq!(kind_of(sql, "sql", "name"), None);
        assert_eq!(kind_of(sql, "sql", "="), None);

        let xml = "<?xml version=\"1.0\"?>\n<note id=\"7\">text</note>\n";
        assert_eq!(kind_of(xml, "xml", "note"), Some("var(--syntax-tag)"));
        assert_eq!(kind_of(xml, "xml", "id"), Some("var(--syntax-property)"));
        assert_eq!(kind_of(xml, "xml", "\"7\""), Some("var(--syntax-string)"));
        assert_eq!(kind_of(xml, "xml", "text"), None);

        let markdown = "# Title\n\nbody\n";
        assert_eq!(
            kind_of(markdown, "md", "Title"),
            Some("var(--color-markdown-heading)")
        );
        assert_eq!(kind_of(markdown, "md", "body"), None);
    }
}
