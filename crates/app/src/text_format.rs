use crate::settings::Outcome;
use dprint_plugin_json::{FormatMemory, configuration::ConfigurationBuilder};
use jsonc_parser::{Scanner, ScannerOptions, tokens::Token};
use std::path::Path;

#[derive(Clone, Copy)]
pub(super) enum TextFormat {
    Json,
    Jsonc,
    Json5,
    Yaml,
}

impl TextFormat {
    pub fn for_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "json" => Some(Self::Json),
            "jsonc" => Some(Self::Jsonc),
            "json5" => Some(Self::Json5),
            "yaml" | "yml" => Some(Self::Yaml),
            _ => None,
        }
    }

    pub fn format(self, text: &str) -> Outcome<Option<String>> {
        match self {
            Self::Json | Self::Jsonc | Self::Json5 => {
                const INVALID: &str = "格式化失败，请检查 JSON 语法";
                let path = Path::new(match self {
                    Self::Jsonc => "input.jsonc",
                    Self::Json5 => "input.json5",
                    _ => "input.json",
                });
                let config = ConfigurationBuilder::new()
                    .package_json_apply_conventions(false)
                    .comment_line_force_space_after_slashes(false)
                    .build();
                let expanded = expand_collections(text).map_err(|_| INVALID)?;
                let input = expanded.as_deref().unwrap_or(text);
                let formatted =
                    dprint_plugin_json::format_text(path, input, &config, &FormatMemory::new())
                        .map_err(|_| INVALID)?;
                Ok(formatted.or(expanded).filter(|value| value != text))
            }
            Self::Yaml => {
                let mut options = pretty_yaml::config::FormatOptions::default();
                options.language.trim_trailing_whitespaces = false;
                let formatted = pretty_yaml::format_text(text, &options)
                    .map_err(|_| "格式化失败，请检查 YAML 语法")?;
                Ok((formatted != text).then_some(formatted))
            }
        }
    }
}

// The formatter preserves inline collections when they fit. Start nonempty
// collections on a new line so compact input opens in a readable form.
fn expand_collections(text: &str) -> Result<Option<String>, jsonc_parser::errors::ParseError> {
    let mut scanner = Scanner::new(text, &ScannerOptions::default());
    let mut after_open = None;
    let mut copied = 0;
    let mut expanded = None;
    while let Some(token) = scanner.scan()? {
        if let Some(open_end) = after_open.take()
            && !matches!(token, Token::CloseBrace | Token::CloseBracket)
            && !text[open_end..scanner.token_start()].contains('\n')
        {
            let expanded = expanded.get_or_insert_with(|| String::with_capacity(text.len()));
            expanded.push_str(&text[copied..open_end]);
            expanded.push('\n');
            copied = open_end;
        }
        if matches!(token, Token::OpenBrace | Token::OpenBracket) {
            after_open = Some(scanner.token_end());
        }
    }
    Ok(expanded.map(|mut expanded| {
        expanded.push_str(&text[copied..]);
        expanded
    }))
}
