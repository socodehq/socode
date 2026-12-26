//! Code coloured by the app theme's syntax groups, for text drawn outside the
//! editor.
use std::{ops::Range, sync::OnceLock};
use syntect::{
    easy::HighlightLines,
    highlighting::{Color, StyleModifier, Theme, ThemeItem},
    parsing::SyntaxSet,
    util::LinesWithEndings,
};
pub(crate) struct HighlightRequest<'a> {
    pub source: &'a str,
    pub path: Option<&'a str>,
    pub fence_tag: Option<&'a str>,
}
pub(crate) struct HighlightedDocument {
    pub lines: Vec<Vec<KindSpan>>,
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

/// `source` a line at a time. Text of no group gets no span.
pub(crate) fn kinds(source: &str, path: Option<&str>) -> Result<Vec<Vec<KindSpan>>, ()> {
    document(source, LineHighlighter::new(path, None))
}

/// A line's spans as text styles, in the colours of the theme painted now.
/// Called at paint, so highlighted code outlives a change of theme.
pub(crate) fn styles(spans: &[KindSpan]) -> Vec<(Range<usize>, gpui::HighlightStyle)> {
    spans
        .iter()
        .map(|span| {
            (
                span.range.clone(),
                gpui::HighlightStyle {
                    color: Some(crate::theme::syntax_color(span.kind)),
                    ..Default::default()
                },
            )
        })
        .collect()
}

fn document(source: &str, mut highlighter: LineHighlighter) -> Result<Vec<Vec<KindSpan>>, ()> {
    LinesWithEndings::from(source)
        .map(|line| highlighter.line(line))
        .collect()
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
            inner: HighlightLines::new(definition, kind_theme()),
        }
    }
    /// One line, with or without its line ending; spans cover its text only.
    pub(crate) fn line(&mut self, line: &str) -> Result<Vec<KindSpan>, ()> {
        let owned;
        let line = if line.ends_with('\n') {
            line
        } else {
            owned = format!("{line}\n");
            &owned
        };
        let text_end = line.trim_end_matches(['\n', '\r']).len();
        let mut spans: Vec<KindSpan> = Vec::new();
        let mut offset = 0;
        for (style, text) in self
            .inner
            .highlight_line(line, syntaxes())
            .map_err(|_| ())?
        {
            let end = (offset + text.len()).min(text_end);
            let kind = (style.foreground.r as usize)
                .checked_sub(1)
                .and_then(|index| KIND_SCOPES.get(index));
            if let Some(&(kind, _)) = kind
                && offset < end
            {
                match spans.last_mut() {
                    Some(last) if last.kind == kind && last.range.end == offset => {
                        last.range.end = end;
                    }
                    _ => spans.push(KindSpan {
                        range: offset..end,
                        kind,
                    }),
                }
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
    let highlighter = LineHighlighter::new(request.path, request.fence_tag);
    Ok(HighlightedDocument {
        lines: document(request.source, highlighter)?,
    })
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

    #[test]
    fn highlighted_code_takes_the_colours_of_the_theme_painted_now() {
        let source = "fn main() {\n    let name = \"text\";\n}\n";
        let document = highlight(HighlightRequest {
            source,
            path: None,
            fence_tag: Some("rust"),
        })
        .unwrap();
        let line = "    let name = \"text\";";
        let color_of = |word: &str| {
            let start = line.find(word).unwrap();
            styles(&document.lines[1])
                .into_iter()
                .find(|(range, _)| range.start <= start && start + word.len() <= range.end)
                .and_then(|(_, style)| style.color)
        };
        let hex = |color: u32| -> Option<gpui::Hsla> { Some(gpui::rgb(color).into()) };
        let mut preferences = crate::settings::Preferences {
            theme: "dark".into(),
            workspace_theme: "harbor".into(),
            ..Default::default()
        };
        crate::theme::configure(&preferences, false);
        assert_eq!(color_of("let"), hex(0xbb9af7));
        assert_eq!(color_of("\"text\""), hex(0x9ece6a));
        assert_eq!(color_of("name"), None);
        // The same highlighted document, once the appearance and the theme
        // change: nothing is highlighted again.
        preferences.theme = "light".into();
        crate::theme::configure(&preferences, false);
        assert_eq!(color_of("let"), hex(0x7847bd));
        preferences.workspace_theme = "default".into();
        crate::theme::configure(&preferences, false);
        assert_eq!(color_of("let"), hex(0x0000ff));
        assert_eq!(color_of("\"text\""), hex(0xa31515));
    }
}
