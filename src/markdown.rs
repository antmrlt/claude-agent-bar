//! Parseur Markdown léger pour styler les réponses de Claude dans la fenêtre
//! flottante (titres, gras, italique, code inline, blocs de code, listes,
//! citations, liens, tableaux et séparateurs).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpanStyle {
    Normal,
    Bold,
    Italic,
    BoldItalic,
    Code,
    Link,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub style: SpanStyle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Heading { level: u8, spans: Vec<Span> },
    Paragraph(Vec<Span>),
    ListItem { marker: String, indent: usize, spans: Vec<Span> },
    Quote(Vec<Span>),
    CodeBlock { lang: String, code: String },
    Table { rows: Vec<Vec<String>>, has_header_sep: bool },
    Rule,
}

/// Convertit du Markdown en liste de blocs structurés.
pub fn parse(input: &str) -> Vec<Block> {
    let lines: Vec<&str> = input.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let raw = lines[i];
        let trimmed = raw.trim();

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Bloc de code ```lang ... ```
        if let Some(after) = trimmed.strip_prefix("```") {
            let lang = after.trim().split_whitespace().next().unwrap_or("").to_string();
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() {
                if lines[i].trim().starts_with("```") {
                    i += 1;
                    break;
                }
                code_lines.push(lines[i]);
                i += 1;
            }
            blocks.push(Block::CodeBlock {
                lang,
                code: code_lines.join("\n"),
            });
            continue;
        }

        // Séparateur horizontal --- / *** / ___
        if is_rule(trimmed) {
            blocks.push(Block::Rule);
            i += 1;
            continue;
        }

        // Titre # .. ######
        if let Some((level, rest)) = parse_heading(trimmed) {
            blocks.push(Block::Heading {
                level,
                spans: parse_inline(rest),
            });
            i += 1;
            continue;
        }

        // Tableau Markdown | a | b |
        if trimmed.starts_with('|') && trimmed.matches('|').count() >= 2 {
            let mut rows = Vec::new();
            let mut has_header_sep = false;
            while i < lines.len() {
                let lt = lines[i].trim();
                if !lt.starts_with('|') || lt.matches('|').count() < 2 {
                    break;
                }
                if is_table_separator(lt) {
                    if rows.len() == 1 {
                        has_header_sep = true;
                    }
                    i += 1;
                    continue;
                }
                rows.push(parse_table_row(lt));
                i += 1;
            }
            if !rows.is_empty() {
                blocks.push(Block::Table { rows, has_header_sep });
            }
            continue;
        }

        // Citation > ...
        if let Some(rest) = trimmed.strip_prefix('>') {
            let mut quote_lines = vec![rest.strip_prefix(' ').unwrap_or(rest)];
            i += 1;
            while i < lines.len() {
                let lt = lines[i].trim();
                if let Some(r) = lt.strip_prefix('>') {
                    quote_lines.push(r.strip_prefix(' ').unwrap_or(r));
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(Block::Quote(parse_inline(&quote_lines.join("\n"))));
            continue;
        }

        // Élément de liste (-, *, •, 1.)
        if let Some((indent, marker, rest)) = parse_list_item(raw) {
            blocks.push(Block::ListItem {
                marker,
                indent,
                spans: parse_inline(rest),
            });
            i += 1;
            continue;
        }

        // Paragraphe (garde les sauts de ligne explicites pour la lisibilité).
        let mut para_lines = vec![trimmed];
        i += 1;
        while i < lines.len() {
            let next_raw = lines[i];
            let next = next_raw.trim();
            if next.is_empty()
                || next.starts_with("```")
                || is_rule(next)
                || parse_heading(next).is_some()
                || next.starts_with('>')
                || (next.starts_with('|') && next.matches('|').count() >= 2)
                || parse_list_item(next_raw).is_some()
            {
                break;
            }
            para_lines.push(next);
            i += 1;
        }
        blocks.push(Block::Paragraph(parse_inline(&para_lines.join("\n"))));
    }

    blocks
}

fn is_rule(s: &str) -> bool {
    let chars: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
    if chars.len() < 3 {
        return false;
    }
    let first = chars[0];
    matches!(first, '-' | '*' | '_') && chars.iter().all(|&c| c == first)
}

fn parse_heading(s: &str) -> Option<(u8, &str)> {
    let hashes = s.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &s[hashes..];
    let rest = rest.strip_prefix(' ')?;
    Some((hashes as u8, rest.trim()))
}

fn is_table_separator(s: &str) -> bool {
    let inner = s.trim_matches('|').trim();
    !inner.is_empty()
        && inner
            .chars()
            .all(|c| matches!(c, '-' | ':' | '|' | ' ' | '\t'))
        && inner.contains('-')
}

fn parse_table_row(s: &str) -> Vec<String> {
    let inner = s.strip_prefix('|').unwrap_or(s);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    inner.split('|').map(|c| c.trim().to_string()).collect()
}

fn parse_list_item(raw: &str) -> Option<(usize, String, &str)> {
    let leading_spaces = raw
        .chars()
        .take_while(|&c| c == ' ' || c == '\t')
        .map(|c| if c == '\t' { 2 } else { 1 })
        .sum::<usize>();
    let indent = (leading_spaces / 2).min(4);
    let trimmed = raw.trim_start();

    for bullet in ["- ", "* ", "• "] {
        if let Some(rest) = trimmed.strip_prefix(bullet) {
            return Some((indent, "•".to_string(), rest));
        }
    }

    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && digits <= 3 {
        let after = &trimmed[digits..];
        if let Some(rest) = after.strip_prefix(". ").or_else(|| after.strip_prefix(") ")) {
            return Some((indent, format!("{}.", &trimmed[..digits]), rest));
        }
    }
    None
}

/// Analyse le formatage inline (`code`, ***bi***, **bold**, *italic*, [lien](url)).
pub fn parse_inline(input: &str) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let mut buf = String::new();
    let bytes = input.as_bytes();
    let mut i = 0;

    let flush = |buf: &mut String, spans: &mut Vec<Span>| {
        if !buf.is_empty() {
            spans.push(Span {
                text: std::mem::take(buf),
                style: SpanStyle::Normal,
            });
        }
    };

    while i < bytes.len() {
        let rest = &input[i..];

        // Code inline `...`
        if bytes[i] == b'`' {
            if let Some(end) = rest[1..].find('`') {
                flush(&mut buf, &mut spans);
                let code = &rest[1..1 + end];
                if !code.is_empty() {
                    spans.push(Span {
                        text: code.to_string(),
                        style: SpanStyle::Code,
                    });
                }
                i += end + 2;
                continue;
            }
        }

        // Image ![alt](url) -> affiche proprement le texte alternatif.
        if bytes[i] == b'!' && rest.starts_with("![") {
            if let Some(close_bracket) = rest[2..].find(']') {
                let after = &rest[2 + close_bracket + 1..];
                if after.starts_with('(') {
                    if let Some(close_paren) = after[1..].find(')') {
                        let alt = rest[2..2 + close_bracket].trim();
                        flush(&mut buf, &mut spans);
                        spans.push(Span {
                            text: if alt.is_empty() { "[image]".to_string() } else { format!("[{alt}]") },
                            style: SpanStyle::Italic,
                        });
                        i += 2 + close_bracket + 1 + 1 + close_paren + 1;
                        continue;
                    }
                }
            }
        }

        // Lien [label](url)
        if bytes[i] == b'[' {
            if let Some(close_bracket) = rest[1..].find(']') {
                let after = &rest[1 + close_bracket + 1..];
                if after.starts_with('(') {
                    if let Some(close_paren) = after[1..].find(')') {
                        let label = &rest[1..1 + close_bracket];
                        flush(&mut buf, &mut spans);
                        spans.push(Span {
                            text: label.to_string(),
                            style: SpanStyle::Link,
                        });
                        i += 1 + close_bracket + 1 + 1 + close_paren + 1;
                        continue;
                    }
                }
            }
        }

        // ***gras italique***
        if rest.starts_with("***") {
            if let Some(end) = rest[3..].find("***") {
                if end > 0 {
                    flush(&mut buf, &mut spans);
                    spans.push(Span {
                        text: rest[3..3 + end].to_string(),
                        style: SpanStyle::BoldItalic,
                    });
                    i += end + 6;
                    continue;
                }
            }
        }

        // **gras** ou __gras__
        for marker in ["**", "__"] {
            if rest.starts_with(marker) {
                if let Some(end) = rest[2..].find(marker) {
                    if end > 0 {
                        flush(&mut buf, &mut spans);
                        spans.push(Span {
                            text: rest[2..2 + end].to_string(),
                            style: SpanStyle::Bold,
                        });
                        i += end + 4;
                        break;
                    }
                }
            }
        }
        if i >= bytes.len() {
            break;
        }
        // Si un marqueur ** ou __ a été consommé, on repart au début de la boucle.
        let new_rest = &input[i..];
        if new_rest.len() != rest.len() {
            continue;
        }

        // *italique* ou _italique_ (évite de casser les identifiants snake_case).
        if bytes[i] == b'*' || bytes[i] == b'_' {
            let m = bytes[i] as char;
            let prev_alnum = i > 0
                && input[..i]
                    .chars()
                    .last()
                    .is_some_and(char::is_alphanumeric);
            let skip_underscore = m == '_' && prev_alnum;
            if !skip_underscore {
                let first_inner = rest[1..].chars().next();
                if first_inner.is_some_and(|c| !c.is_whitespace() && c != m) {
                    if let Some(end) = rest[1..].find(m) {
                        let inner = &rest[1..1 + end];
                        let after_alnum = rest[1 + end + 1..]
                            .chars()
                            .next()
                            .is_some_and(char::is_alphanumeric);
                        if !inner.is_empty()
                            && !inner.ends_with(char::is_whitespace)
                            && !(m == '_' && after_alnum)
                        {
                            flush(&mut buf, &mut spans);
                            spans.push(Span {
                                text: inner.to_string(),
                                style: SpanStyle::Italic,
                            });
                            i += end + 2;
                            continue;
                        }
                    }
                }
            }
        }

        let ch = rest.chars().next().unwrap();
        buf.push(ch);
        i += ch.len_utf8();
    }

    flush(&mut buf, &mut spans);
    spans
}

/// Formate un tableau Markdown en colonnes alignées (pour affichage monospace).
pub fn format_table(rows: &[Vec<String>], has_header_sep: bool) -> String {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if cols == 0 {
        return String::new();
    }
    let mut widths = vec![0usize; cols];
    for r in rows {
        for (c, cell) in r.iter().enumerate() {
            widths[c] = widths[c].max(cell.chars().count());
        }
    }
    let fmt_row = |r: &[String]| -> String {
        (0..cols)
            .map(|c| {
                let cell = r.get(c).map(String::as_str).unwrap_or("");
                let pad = widths[c].saturating_sub(cell.chars().count());
                format!("{cell}{}", " ".repeat(pad))
            })
            .collect::<Vec<_>>()
            .join("  │  ")
    };
    let mut out = Vec::new();
    for (idx, r) in rows.iter().enumerate() {
        out.push(fmt_row(r));
        if idx == 0 && has_header_sep {
            let sep = widths
                .iter()
                .map(|&w| "─".repeat(w))
                .collect::<Vec<_>>()
                .join("──┼──");
            out.push(sep);
        }
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_lists_code_and_quote() {
        let md = "# Titre\n\nTexte **gras** et `code` [ici](https://x.y).\n\n- un\n  - deux\n> note\n```rust\nlet x = 1;\n```\n---";
        let blocks = parse(md);
        assert_eq!(blocks.len(), 7);
        assert!(matches!(&blocks[0], Block::Heading { level: 1, .. }));
        assert!(matches!(&blocks[1], Block::Paragraph(spans) if spans.iter().any(|s| s.style == SpanStyle::Bold) && spans.iter().any(|s| s.style == SpanStyle::Code) && spans.iter().any(|s| s.style == SpanStyle::Link && s.text == "ici")));
        assert!(matches!(&blocks[2], Block::ListItem { indent: 0, marker, .. } if marker == "•"));
        assert!(matches!(&blocks[3], Block::ListItem { indent: 1, marker, .. } if marker == "•"));
        assert!(matches!(&blocks[4], Block::Quote(_)));
        assert!(matches!(&blocks[5], Block::CodeBlock { lang, code } if lang == "rust" && code == "let x = 1;"));
        assert!(matches!(&blocks[6], Block::Rule));
    }

    #[test]
    fn preserves_snake_case_and_formats_tables() {
        let spans = parse_inline("foo_bar_baz et *italique*");
        assert_eq!(spans[0], Span { text: "foo_bar_baz et ".into(), style: SpanStyle::Normal });
        assert_eq!(spans[1], Span { text: "italique".into(), style: SpanStyle::Italic });

        let blocks = parse("| A | BB |\n|---|----|\n| 1 | 22 |");
        assert!(matches!(&blocks[0], Block::Table { has_header_sep: true, rows } if rows.len() == 2));
        if let Block::Table { rows, has_header_sep } = &blocks[0] {
            let t = format_table(rows, *has_header_sep);
            assert!(t.contains("──┼──"));
        }
    }
}
