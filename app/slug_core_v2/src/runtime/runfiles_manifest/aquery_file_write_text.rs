//! A pinned Bazel 9.2 text witness for presence of FileContentsProvider.

use std::collections::BTreeMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use slug_identity_v2::CanonicalLabel;

use super::bazel::bazel_owner_label;
use super::inventory::MAX_PATH_BYTES;

pub(super) const MAX_BYTES: usize = 2 << 20;
const MAX_ROWS: usize = 1024;
const MAX_LINE_BYTES: usize = 32 << 10;
const MAX_BODY_BYTES: usize = 16 << 10;

pub(super) struct FileWriteText<'a> {
    rows: BTreeMap<String, BTreeMap<&'a str, Row<'a>>>,
    remaining: usize,
}

pub(super) struct Row<'a> {
    pub(super) configuration: &'a str,
    pub(super) platform: Option<CanonicalLabel>,
    pub(super) key: &'a str,
    pub(super) contents: Option<(&'a str, bool)>,
}

impl<'a> FileWriteText<'a> {
    pub(super) fn parse(bytes: &'a [u8]) -> Result<Self, &'static str> {
        if bytes.len() > MAX_BYTES {
            return Err("Bazel FileWrite text byte limit");
        }
        let text = std::str::from_utf8(bytes).map_err(|_| "invalid Bazel FileWrite text UTF-8")?;
        let body = text
            .strip_suffix("\n\n")
            .filter(|body| !body.is_empty())
            .ok_or("invalid Bazel FileWrite text framing")?;
        let mut rows = BTreeMap::<_, BTreeMap<_, _>>::new();
        let mut remaining = 0;
        for block in body.split("\n\n") {
            remaining += 1;
            if remaining > MAX_ROWS {
                return Err("Bazel FileWrite text row limit");
            }
            let (owner, output, row) = parse_row(block)?;
            if rows.entry(owner).or_default().insert(output, row).is_some() {
                return Err("ambiguous Bazel FileWrite text owner and output");
            }
        }
        Ok(Self { rows, remaining })
    }

    pub(super) fn take(&mut self, owner: &str, output: &str) -> Option<Row<'a>> {
        let row = self.rows.get_mut(owner)?.remove(output)?;
        self.remaining -= 1;
        Some(row)
    }

    pub(super) fn is_complete(&self) -> bool {
        self.remaining == 0
    }
}

fn parse_row(block: &str) -> Result<(String, &str, Row<'_>), &'static str> {
    if block
        .split('\n')
        .any(|line| line.len() > MAX_LINE_BYTES || line.chars().any(char::is_control))
    {
        return Err("invalid or oversized Bazel FileWrite text line");
    }
    let mut lines = block.split('\n').peekable();
    let header = lines.next().ok_or("missing Bazel FileWrite title")?;
    if !header.starts_with("action '") || !header.ends_with('\'') {
        return Err("invalid Bazel FileWrite title");
    }
    let mut field = |prefix| lines.next().and_then(|line| line.strip_prefix(prefix));
    if field("  Mnemonic: ") != Some("FileWrite") {
        return Err("unexpected Bazel FileWrite mnemonic");
    }
    let owner = field("  Target: ").ok_or("missing Bazel FileWrite owner")?;
    let owner = label(owner)?.to_string();
    let configuration = field("  Configuration: ")
        .filter(|value| !value.is_empty() && value.len() <= MAX_PATH_BYTES)
        .ok_or("invalid Bazel FileWrite configuration mnemonic")?;
    let platform = if lines
        .peek()
        .is_some_and(|line| line.starts_with("  Execution platform: "))
    {
        Some(label(
            lines
                .next()
                .unwrap()
                .strip_prefix("  Execution platform: ")
                .unwrap(),
        )?)
    } else {
        None
    };
    let key = lines
        .next()
        .and_then(|line| line.strip_prefix("  ActionKey: "))
        .filter(|value| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        })
        .ok_or("invalid Bazel FileWrite ActionKey")?;
    let inputs = lines
        .next()
        .and_then(|line| line.strip_prefix("  Inputs: ["))
        .and_then(|field| field.strip_suffix(']'))
        .ok_or("invalid Bazel FileWrite inputs")?;
    let output = lines
        .next()
        .and_then(|line| line.strip_prefix("  Outputs: ["))
        .and_then(|field| field.strip_suffix(']'))
        .filter(|path| singleton_path(path))
        .ok_or("Bazel FileWrite text requires one unambiguous output path")?;
    // These fields can be present for a non-provider with the same mnemonic.
    // The authoritative inputs and execution information remain in jsonproto.
    let mut has_execution_fields = false;
    for (prefix, end) in [("  Environment: [", ']'), ("  ExecutionInfo: {", '}')] {
        if lines.peek().is_some_and(|line| line.starts_with(prefix)) {
            let entry = lines.next().unwrap().strip_prefix(prefix).unwrap();
            if entry.strip_suffix(end).is_none_or(str::is_empty) {
                return Err("invalid Bazel FileWrite optional execution field");
            }
            has_execution_fields = true;
        }
    }
    let contents = if let Some(line) = lines.next() {
        let executable = match line {
            "  IsExecutable: true" => true,
            "  IsExecutable: false" => false,
            _ => return Err("unknown Bazel FileWrite text field"),
        };
        let body = lines
            .next()
            .and_then(|line| line.strip_prefix("  FileWriteContents: ["))
            .and_then(|field| field.strip_suffix(']'))
            .ok_or("missing Bazel FileWrite provider contents")?;
        if lines.next().is_some() || !inputs.is_empty() || has_execution_fields {
            return Err("unexpected Bazel FileWrite provider facts");
        }
        Some((body, executable))
    } else {
        None
    };
    Ok((
        owner,
        output,
        Row {
            configuration,
            platform,
            key,
            contents,
        },
    ))
}

fn singleton_path(path: &str) -> bool {
    // Text leaves list delimiters and literal backslashes unescaped. Under
    // this contract Unicode escape sequences cannot impersonate exact paths.
    path.len() <= MAX_PATH_BYTES
        && path
            .bytes()
            .all(|byte| matches!(byte, b' '..=b'~') && !b"[],\\".contains(&byte))
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

pub(super) fn label(text: &str) -> Result<CanonicalLabel, &'static str> {
    if text.len() > MAX_PATH_BYTES {
        return Err("oversized Bazel FileWrite label");
    }
    CanonicalLabel::parse(&bazel_owner_label(text)).map_err(|_| "invalid Bazel FileWrite label")
}

pub(super) fn decode_body(body: &str) -> Result<String, &'static str> {
    if body.len() > MAX_BODY_BYTES.div_ceil(3) * 4 {
        return Err("Bazel FileWrite text body byte limit");
    }
    let bytes = STANDARD
        .decode(body)
        .map_err(|_| "invalid Bazel FileWrite text Base64")?;
    if bytes.len() > MAX_BODY_BYTES {
        return Err("Bazel FileWrite text body byte limit");
    }
    // Formatter writes UTF-8 of the widened internal string. Logical bytes
    // remain the Latin-1 projection already used by the jsonproto comparison.
    let text = String::from_utf8(bytes).map_err(|_| "invalid Bazel FileWrite body UTF-8")?;
    if text.chars().any(|character| u32::from(character) > 255) {
        return Err("Bazel FileWrite text body is outside internal Latin-1");
    }
    Ok(text)
}

#[cfg(test)]
pub(super) fn control_row(output: &str, key: &str, fields: &str) -> String {
    format!(
        concat!(
            "action 'FileWrite output'\n",
            "  Mnemonic: FileWrite\n",
            "  Target: @@//:write\n",
            "  Configuration: opt\n",
            "  Execution platform: @@//:platform\n",
            "  ActionKey: {}\n",
            "  Inputs: []\n",
            "  Outputs: [{}]\n",
            "{}\n",
        ),
        key, output, fields
    )
}

#[test]
fn bazel_file_write_text_keeps_zero_distinct_from_absent_provider() {
    let output = "bazel-out/opt/bin/output";
    let key = "1".repeat(64);
    let empty = control_row(
        output,
        &key,
        "  IsExecutable: false\n  FileWriteContents: []\n",
    );
    let mut rows = FileWriteText::parse(empty.as_bytes()).unwrap();
    let row = rows.take("@@//:write", output).unwrap();
    assert_eq!(row.contents, Some(("", false)));
    assert_eq!(decode_body("").unwrap(), "");
    assert!(rows.is_complete());
    let absent = control_row(output, &key, "");
    let mut rows = FileWriteText::parse(absent.as_bytes()).unwrap();
    assert!(rows.take("@@//:write", output).unwrap().contents.is_none());
    for text in [
        control_row(output, &key, "  IsExecutable: false\n"),
        control_row(output, &key, "  FileWriteContents: []\n"),
        control_row(output, &key, "  Unexpected: []\n"),
        control_row("a, b", &key, ""),
        control_row("a\\u0041", &key, ""),
        format!("{empty}{empty}"),
    ] {
        assert!(FileWriteText::parse(text.as_bytes()).is_err());
    }
}
