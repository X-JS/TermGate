use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{Color32, FontId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SyntaxLanguage {
    Shell,
    Yaml,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SyntaxKind {
    Plain,
    Keyword,
    String,
    Comment,
    Number,
    Constant,
    Variable,
    Property,
    Operator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SyntaxSpan {
    pub start: usize,
    pub end: usize,
    pub kind: SyntaxKind,
}

pub(crate) struct HighlightColors {
    pub text: Color32,
    pub keyword: Color32,
    pub string: Color32,
    pub comment: Color32,
    pub number: Color32,
    pub variable: Color32,
    pub property: Color32,
    pub operator: Color32,
}

impl HighlightColors {
    fn color(&self, kind: SyntaxKind) -> Color32 {
        match kind {
            SyntaxKind::Plain => self.text,
            SyntaxKind::Keyword => self.keyword,
            SyntaxKind::String => self.string,
            SyntaxKind::Comment => self.comment,
            SyntaxKind::Number | SyntaxKind::Constant => self.number,
            SyntaxKind::Variable => self.variable,
            SyntaxKind::Property => self.property,
            SyntaxKind::Operator => self.operator,
        }
    }
}

/// Pick a syntax language for the previewed remote path. Only `.sh` and
/// `.yaml` / `.yml` are highlighted.
pub(crate) fn language_for_path(path: &str) -> Option<SyntaxLanguage> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let (_, extension) = name.rsplit_once('.')?;
    match extension.to_ascii_lowercase().as_str() {
        "sh" => Some(SyntaxLanguage::Shell),
        "yaml" | "yml" => Some(SyntaxLanguage::Yaml),
        _ => None,
    }
}

pub(crate) fn highlight_job(
    content: &str,
    language: Option<SyntaxLanguage>,
    font_id: FontId,
    colors: &HighlightColors,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    match language {
        Some(language) => {
            for span in highlight(content, language) {
                let format = TextFormat {
                    font_id: font_id.clone(),
                    color: colors.color(span.kind),
                    ..Default::default()
                };
                job.append(&content[span.start..span.end], 0.0, format);
            }
        }
        None => {
            job.append(content, 0.0, TextFormat::simple(font_id, colors.text));
        }
    }
    job
}

pub(crate) fn highlight(content: &str, language: SyntaxLanguage) -> Vec<SyntaxSpan> {
    match language {
        SyntaxLanguage::Shell => shell_spans(content),
        SyntaxLanguage::Yaml => yaml_spans(content),
    }
}

struct SpanBuilder {
    spans: Vec<SyntaxSpan>,
    cursor: usize,
    len: usize,
}

impl SpanBuilder {
    fn new(len: usize) -> Self {
        Self {
            spans: Vec::new(),
            cursor: 0,
            len,
        }
    }

    fn push(&mut self, start: usize, end: usize, kind: SyntaxKind) {
        if end <= start {
            return;
        }
        let start = start.max(self.cursor);
        if end <= start {
            return;
        }
        if start > self.cursor {
            self.push_raw(self.cursor, start, SyntaxKind::Plain);
        }
        self.push_raw(start, end, kind);
        self.cursor = end;
    }

    fn push_raw(&mut self, start: usize, end: usize, kind: SyntaxKind) {
        if start >= end {
            return;
        }
        if let Some(last) = self.spans.last_mut()
            && last.end == start
            && last.kind == kind
        {
            last.end = end;
            return;
        }
        self.spans.push(SyntaxSpan { start, end, kind });
    }

    fn finish(mut self) -> Vec<SyntaxSpan> {
        if self.cursor < self.len {
            self.push_raw(self.cursor, self.len, SyntaxKind::Plain);
        }
        self.spans
    }
}

fn char_len(text: &str, index: usize) -> usize {
    text[index..]
        .chars()
        .next()
        .map(char::len_utf8)
        .unwrap_or(1)
}

fn next_char_boundary(text: &str, index: usize) -> usize {
    (index + 1..=text.len())
        .find(|&candidate| text.is_char_boundary(candidate))
        .unwrap_or(text.len())
}

fn skip_escaped(text: &str, slash: usize, limit: usize) -> usize {
    let next = slash + 1;
    if next >= limit {
        return limit;
    }
    next_char_boundary(text, next).min(limit)
}

fn find_line_end(text: &str, start: usize) -> usize {
    text[start..]
        .find('\n')
        .map(|offset| start + offset)
        .unwrap_or(text.len())
}

const SHELL_KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "case", "esac", "for", "while", "until", "do", "done",
    "in", "function", "select", "time", "coproc", "echo", "cd", "pwd", "export", "local",
    "readonly", "return", "exit", "source", "set", "unset", "shift", "test", "printf", "read",
    "trap", "eval", "exec", "true", "false", "break", "continue",
];

fn is_shell_word_break(byte: u8) -> bool {
    matches!(
        byte,
        b' ' | b'\t' | b'\n' | b'\r' | b';' | b'|' | b'&' | b'(' | b')' | b'{' | b'}'
    )
}

fn is_shell_operator(byte: u8) -> bool {
    matches!(
        byte,
        b'|' | b'&' | b';' | b'<' | b'>' | b'(' | b')' | b'{' | b'}' | b'[' | b']' | b'='
    )
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn shell_spans(content: &str) -> Vec<SyntaxSpan> {
    let bytes = content.as_bytes();
    let len = content.len();
    let mut out = SpanBuilder::new(len);
    let mut i = 0;
    while i < len {
        let byte = bytes[i];
        if byte == b'#' && (i == 0 || is_shell_word_break(bytes[i - 1])) {
            let end = find_line_end(content, i);
            out.push(i, end, SyntaxKind::Comment);
            i = end;
            continue;
        }
        if byte == b'\'' {
            let mut end = i + 1;
            while end < len {
                if bytes[end] == b'\'' {
                    end += 1;
                    break;
                }
                end += char_len(content, end);
            }
            out.push(i, end, SyntaxKind::String);
            i = end;
            continue;
        }
        if byte == b'"' {
            let mut end = i + 1;
            while end < len {
                match bytes[end] {
                    b'\\' => end = skip_escaped(content, end, len),
                    b'"' => {
                        end += 1;
                        break;
                    }
                    _ => end += char_len(content, end),
                }
            }
            out.push(i, end, SyntaxKind::String);
            i = end;
            continue;
        }
        if byte == b'\\' {
            let end = skip_escaped(content, i, len);
            out.push(i, end, SyntaxKind::Plain);
            i = end;
            continue;
        }
        if byte == b'$'
            && let Some(end) = scan_shell_variable(content, i)
        {
            out.push(i, end, SyntaxKind::Variable);
            i = end;
            continue;
        }
        if byte.is_ascii_digit() && (i == 0 || !is_word_byte(bytes[i - 1])) {
            let mut end = i + 1;
            while end < len && (bytes[end].is_ascii_digit() || bytes[end] == b'.') {
                end += 1;
            }
            out.push(i, end, SyntaxKind::Number);
            i = end;
            continue;
        }
        if is_ident_start(byte) {
            let mut end = i + 1;
            while end < len && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            let word = &content[i..end];
            let kind = if SHELL_KEYWORDS.contains(&word) {
                SyntaxKind::Keyword
            } else {
                SyntaxKind::Plain
            };
            out.push(i, end, kind);
            i = end;
            continue;
        }
        if is_shell_operator(byte) {
            let mut end = i + 1;
            while end < len && is_shell_operator(bytes[end]) {
                end += 1;
            }
            out.push(i, end, SyntaxKind::Operator);
            i = end;
            continue;
        }
        let end = i + char_len(content, i);
        out.push(i, end, SyntaxKind::Plain);
        i = end;
    }
    out.finish()
}

fn scan_shell_variable(content: &str, start: usize) -> Option<usize> {
    let bytes = content.as_bytes();
    let len = bytes.len();
    let next = start + 1;
    if next >= len {
        return None;
    }
    match bytes[next] {
        b'{' => {
            let mut end = next + 1;
            while end < len {
                match bytes[end] {
                    b'}' => return Some(end + 1),
                    b'\n' => return Some(end),
                    _ => end += char_len(content, end),
                }
            }
            Some(end)
        }
        b'0'..=b'9' => Some(next + 1),
        b'@' | b'*' | b'#' | b'?' | b'-' | b'$' | b'!' => Some(next + 1),
        b'A'..=b'Z' | b'a'..=b'z' | b'_' => {
            let mut end = next + 1;
            while end < len && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            Some(end)
        }
        _ => None,
    }
}

fn yaml_spans(content: &str) -> Vec<SyntaxSpan> {
    let len = content.len();
    let mut out = SpanBuilder::new(len);
    let mut block_indent: Option<usize> = None;
    let mut line_start = 0;
    while line_start < len {
        let line_end = find_line_end(content, line_start);
        let next_line = if line_end < len {
            line_end + 1
        } else {
            line_end
        };
        let line = &content[line_start..line_end];
        let bytes = line.as_bytes();
        let indent = bytes
            .iter()
            .take_while(|byte| matches!(byte, b' ' | b'\t'))
            .count();
        let trimmed = &line[indent..];

        if let Some(block) = block_indent {
            if trimmed.is_empty() || indent > block {
                out.push(line_start, line_end, SyntaxKind::String);
                out.push(line_end, next_line, SyntaxKind::Plain);
                line_start = next_line;
                continue;
            }
            block_indent = None;
        }

        out.push(line_start, line_start + indent, SyntaxKind::Plain);
        if trimmed.is_empty() {
            out.push(line_start + indent, line_end, SyntaxKind::Plain);
            out.push(line_end, next_line, SyntaxKind::Plain);
            line_start = next_line;
            continue;
        }

        let mut cursor = indent;
        if indent == 0
            && (trimmed.starts_with("---") || trimmed.starts_with("..."))
            && (trimmed.len() == 3 || matches!(trimmed.as_bytes()[3], b' ' | b'\t'))
        {
            out.push(line_start, line_start + 3, SyntaxKind::Keyword);
            cursor = 3;
            skip_yaml_spaces(line, &mut cursor, line_start, &mut out);
        }

        loop {
            let rest = &line[cursor..];
            if rest == "-" || rest.starts_with("- ") || rest.starts_with("-\t") {
                out.push(
                    line_start + cursor,
                    line_start + cursor + 1,
                    SyntaxKind::Operator,
                );
                cursor += 1;
                skip_yaml_spaces(line, &mut cursor, line_start, &mut out);
            } else {
                break;
            }
        }

        if let Some(colon) = find_yaml_key_colon(line, cursor) {
            let key_end = line[..colon].trim_end_matches([' ', '\t']).len();
            if key_end > cursor {
                out.push(
                    line_start + cursor,
                    line_start + key_end,
                    SyntaxKind::Property,
                );
                out.push(line_start + key_end, line_start + colon, SyntaxKind::Plain);
                out.push(
                    line_start + colon,
                    line_start + colon + 1,
                    SyntaxKind::Operator,
                );
                cursor = colon + 1;

                let value = &line[cursor..];
                let value_trim = value.trim_start_matches([' ', '\t']);
                let value_indent = value.len() - value_trim.len();
                if is_block_scalar_header(value_trim) {
                    if value_indent > 0 {
                        out.push(
                            line_start + cursor,
                            line_start + cursor + value_indent,
                            SyntaxKind::Plain,
                        );
                    }
                    let indicator_end = cursor + value_indent + 1;
                    out.push(
                        line_start + cursor + value_indent,
                        line_start + indicator_end,
                        SyntaxKind::Operator,
                    );
                    lex_yaml_fragment(line, line_start, indicator_end, line.len(), &mut out);
                    block_indent = Some(indent);
                    out.push(line_end, next_line, SyntaxKind::Plain);
                    line_start = next_line;
                    continue;
                }
            }
        }

        lex_yaml_fragment(line, line_start, cursor, line.len(), &mut out);
        out.push(line_end, next_line, SyntaxKind::Plain);
        line_start = next_line;
    }
    out.finish()
}

fn skip_yaml_spaces(line: &str, cursor: &mut usize, line_start: usize, out: &mut SpanBuilder) {
    let start = *cursor;
    while *cursor < line.len() && matches!(line.as_bytes()[*cursor], b' ' | b'\t') {
        *cursor += 1;
    }
    out.push(line_start + start, line_start + *cursor, SyntaxKind::Plain);
}

fn find_yaml_key_colon(line: &str, start: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = start;
    while i < line.len() {
        let byte = bytes[i];
        match quote {
            Some(b'"') => {
                if byte == b'\\' {
                    i += 2;
                    continue;
                }
                if byte == b'"' {
                    quote = None;
                }
            }
            Some(_) => {
                if byte == b'\'' {
                    if i + 1 < line.len() && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    quote = None;
                }
            }
            None => {
                if byte == b'#' && (i == start || matches!(bytes[i - 1], b' ' | b'\t')) {
                    return None;
                }
                if byte == b'\'' || byte == b'"' {
                    quote = Some(byte);
                } else if matches!(byte, b'[' | b'{') {
                    return None;
                } else if byte == b':'
                    && (i + 1 == line.len() || matches!(bytes[i + 1], b' ' | b'\t'))
                {
                    return Some(i);
                }
            }
        }
        i += 1;
    }
    None
}

fn is_block_scalar_header(text: &str) -> bool {
    let mut chars = text.chars();
    if !matches!(chars.next(), Some('|') | Some('>')) {
        return false;
    }
    let mut rest = chars.peekable();
    while let Some(&ch) = rest.peek() {
        if ch == '+' || ch == '-' || ch.is_ascii_digit() {
            rest.next();
        } else {
            break;
        }
    }
    match rest.peek() {
        None => true,
        Some(&ch) => ch == ' ' || ch == '\t',
    }
}

fn lex_yaml_fragment(line: &str, base: usize, start: usize, end: usize, out: &mut SpanBuilder) {
    let bytes = line.as_bytes();
    let mut i = start;
    while i < end {
        let byte = bytes[i];
        if byte == b'#' && (i == 0 || matches!(bytes[i - 1], b' ' | b'\t')) {
            out.push(base + i, base + end, SyntaxKind::Comment);
            return;
        }
        if byte == b'\'' {
            let mut close = i + 1;
            while close < end {
                if bytes[close] == b'\'' {
                    if close + 1 < end && bytes[close + 1] == b'\'' {
                        close += 2;
                        continue;
                    }
                    close += 1;
                    break;
                }
                close += 1;
            }
            out.push(base + i, base + close, SyntaxKind::String);
            i = close;
            continue;
        }
        if byte == b'"' {
            let mut close = i + 1;
            while close < end {
                match bytes[close] {
                    b'\\' => close = skip_escaped(line, close, end),
                    b'"' => {
                        close += 1;
                        break;
                    }
                    _ => close += char_len(line, close).min(end - close),
                }
            }
            out.push(base + i, base + close, SyntaxKind::String);
            i = close;
            continue;
        }
        if matches!(byte, b'&' | b'*' | b'!')
            && (i == start || !contains_word_byte_before(bytes, i))
        {
            let mut word_end = i + 1;
            while word_end < end
                && (bytes[word_end].is_ascii_alphanumeric()
                    || matches!(bytes[word_end], b'_' | b'-' | b'.' | b'/'))
            {
                word_end += 1;
            }
            if word_end > i + 1 {
                out.push(base + i, base + word_end, SyntaxKind::Variable);
                i = word_end;
                continue;
            }
        }
        if byte.is_ascii_digit() && (i == start || !is_yaml_word_byte(bytes[i - 1])) {
            if let Some(number_end) = scan_yaml_number(bytes, i, end) {
                out.push(base + i, base + number_end, SyntaxKind::Number);
                i = number_end;
                continue;
            }
        }
        if byte == b'~' || byte.is_ascii_alphabetic() || byte == b'_' {
            let mut word_end = i + 1;
            while word_end < end && !is_yaml_word_delimiter(bytes[word_end]) {
                word_end += 1;
            }
            let word = &line[i..word_end];
            let kind = if is_yaml_constant(word) {
                SyntaxKind::Constant
            } else {
                SyntaxKind::Plain
            };
            out.push(base + i, base + word_end, kind);
            i = word_end;
            continue;
        }
        if matches!(
            byte,
            b':' | b',' | b'[' | b']' | b'{' | b'}' | b'|' | b'>' | b'-' | b'?' | b'='
        ) {
            out.push(base + i, base + i + 1, SyntaxKind::Operator);
            i += 1;
            continue;
        }
        let next = i + char_len(line, i).min(end - i);
        out.push(base + i, base + next, SyntaxKind::Plain);
        i = next;
    }
}

fn contains_word_byte_before(bytes: &[u8], index: usize) -> bool {
    index > 0 && is_yaml_word_byte(bytes[index - 1])
}

fn is_yaml_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_yaml_word_delimiter(byte: u8) -> bool {
    byte.is_ascii_whitespace()
        || matches!(
            byte,
            b':' | b','
                | b'['
                | b']'
                | b'{'
                | b'}'
                | b'|'
                | b'>'
                | b'\''
                | b'"'
                | b'&'
                | b'*'
                | b'!'
        )
}

fn scan_yaml_number(bytes: &[u8], start: usize, end: usize) -> Option<usize> {
    let mut i = start;
    if bytes[i] == b'-' {
        i += 1;
    }
    if i >= end {
        return None;
    }
    if i + 1 < end && bytes[i] == b'0' && matches!(bytes[i + 1], b'x' | b'X') {
        i += 2;
        let digits = i;
        while i < end && bytes[i].is_ascii_hexdigit() {
            i += 1;
        }
        if i == digits {
            return None;
        }
    } else {
        let digits = i;
        while i < end && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == digits {
            return None;
        }
        if i < end && bytes[i] == b'.' {
            let mut fraction = i + 1;
            while fraction < end && bytes[fraction].is_ascii_digit() {
                fraction += 1;
            }
            if fraction > i + 1 {
                i = fraction;
            }
        }
    }
    if i < end && is_yaml_word_byte(bytes[i]) {
        return None;
    }
    Some(i)
}

fn is_yaml_constant(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "~"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans_of(source: &str, language: SyntaxLanguage) -> Vec<(&str, SyntaxKind)> {
        let spans = highlight(source, language);
        let mut cursor = 0;
        for span in &spans {
            assert_eq!(
                span.start, cursor,
                "spans must be contiguous for {source:?}"
            );
            assert!(source.is_char_boundary(span.start));
            assert!(source.is_char_boundary(span.end));
            assert!(span.start < span.end);
            cursor = span.end;
        }
        assert_eq!(cursor, source.len());
        spans
            .into_iter()
            .map(|span| (&source[span.start..span.end], span.kind))
            .collect()
    }

    fn assert_span(source: &str, language: SyntaxLanguage, text: &str, kind: SyntaxKind) {
        let _ = spans_of(source, language);
        let spans = highlight(source, language);
        let start = source
            .find(text)
            .unwrap_or_else(|| panic!("missing {text:?} in {source:?}"));
        let end = start + text.len();
        assert!(
            spans
                .iter()
                .any(|span| { span.kind == kind && span.start <= start && span.end >= end }),
            "expected {text:?} as {kind:?} in {:?}",
            spans
                .iter()
                .map(|span| (&source[span.start..span.end], span.kind))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn language_detection_only_supports_sh_and_yaml() {
        assert_eq!(
            language_for_path("/srv/app/deploy.sh"),
            Some(SyntaxLanguage::Shell)
        );
        assert_eq!(
            language_for_path("/srv/app/values.yaml"),
            Some(SyntaxLanguage::Yaml)
        );
        assert_eq!(
            language_for_path("/srv/app/values.YML"),
            Some(SyntaxLanguage::Yaml)
        );
        assert_eq!(language_for_path("/srv/app/readme.md"), None);
        assert_eq!(language_for_path("/srv/app/Makefile"), None);
    }

    #[test]
    fn shell_highlights_comments_keywords_strings_variables_and_numbers() {
        let source = "#!/bin/sh\n# note\necho \"hello $USER\"\nif [ $# -gt 1 ]; then\n  name=${NAME:-default}\n  echo 'hi' # tail\n  sleep 42\nfi\n";
        assert_span(
            source,
            SyntaxLanguage::Shell,
            "#!/bin/sh",
            SyntaxKind::Comment,
        );
        assert_span(source, SyntaxLanguage::Shell, "# note", SyntaxKind::Comment);
        assert_span(source, SyntaxLanguage::Shell, "echo", SyntaxKind::Keyword);
        assert_span(
            source,
            SyntaxLanguage::Shell,
            "\"hello $USER\"",
            SyntaxKind::String,
        );
        assert_span(source, SyntaxLanguage::Shell, "if", SyntaxKind::Keyword);
        assert_span(source, SyntaxLanguage::Shell, "$#", SyntaxKind::Variable);
        assert_span(
            source,
            SyntaxLanguage::Shell,
            "${NAME:-default}",
            SyntaxKind::Variable,
        );
        assert_span(source, SyntaxLanguage::Shell, "'hi'", SyntaxKind::String);
        assert_span(source, SyntaxLanguage::Shell, "# tail", SyntaxKind::Comment);
        assert_span(source, SyntaxLanguage::Shell, "42", SyntaxKind::Number);
        assert_span(source, SyntaxLanguage::Shell, "then", SyntaxKind::Keyword);
        assert_span(source, SyntaxLanguage::Shell, "fi", SyntaxKind::Keyword);
    }

    #[test]
    fn yaml_highlights_keys_values_constants_comments_and_block_scalars() {
        let source = "# config\nname: demo\ncount: 42\nenabled: true\nurl: \"https://example.test\"\nscript: |\n  echo \"hi\"\n  # inside block\nlist:\n  - item\n  - key: 'value'\n";
        assert_span(
            source,
            SyntaxLanguage::Yaml,
            "# config",
            SyntaxKind::Comment,
        );
        assert_span(source, SyntaxLanguage::Yaml, "name", SyntaxKind::Property);
        assert_span(source, SyntaxLanguage::Yaml, "demo", SyntaxKind::Plain);
        assert_span(source, SyntaxLanguage::Yaml, "count", SyntaxKind::Property);
        assert_span(source, SyntaxLanguage::Yaml, "42", SyntaxKind::Number);
        assert_span(
            source,
            SyntaxLanguage::Yaml,
            "enabled",
            SyntaxKind::Property,
        );
        assert_span(source, SyntaxLanguage::Yaml, "true", SyntaxKind::Constant);
        assert_span(
            source,
            SyntaxLanguage::Yaml,
            "\"https://example.test\"",
            SyntaxKind::String,
        );
        assert_span(source, SyntaxLanguage::Yaml, "script", SyntaxKind::Property);
        assert_span(
            source,
            SyntaxLanguage::Yaml,
            "  echo \"hi\"",
            SyntaxKind::String,
        );
        assert_span(
            source,
            SyntaxLanguage::Yaml,
            "  # inside block",
            SyntaxKind::String,
        );
        assert_span(source, SyntaxLanguage::Yaml, "list", SyntaxKind::Property);
        assert_span(source, SyntaxLanguage::Yaml, "item", SyntaxKind::Plain);
        assert_span(source, SyntaxLanguage::Yaml, "key", SyntaxKind::Property);
        assert_span(source, SyntaxLanguage::Yaml, "'value'", SyntaxKind::String);
    }
}
