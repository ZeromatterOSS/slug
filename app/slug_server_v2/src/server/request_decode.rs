//! Decode the bounded request frame and admit formatter strings before unescaping.

use std::fmt;

use serde::Deserialize;
use serde::de;
use serde::de::DeserializeSeed;
use serde_json::value::RawValue;
use slug_configuration_v2::CommandConfigurationOverlay;
use slug_core_v2::runtime::CQUERY_STARLARK_NAME_MAX_BYTES;
use slug_core_v2::runtime::CQUERY_STARLARK_SOURCE_MAX_BYTES;

use super::AqueryRequest;
use super::BuildRequest;
use super::BzlmodRequestInputs;
use super::CqueryOutput;
use super::CqueryRequest;
use super::DaemonRequest;
use super::QueryRequest;
use super::RepositoryEnvironmentRequestInputs;
use super::default_true;

// The socket decoder keeps formatter strings borrowed until their decoded
// sizes are admitted. The public request types retain their ordinary serde API.
#[derive(Deserialize)]
struct IncomingCquery<'a> {
    expression: String,
    #[serde(default = "default_true")]
    include_implicit: bool,
    #[serde(default = "default_true")]
    include_tool: bool,
    #[serde(default)]
    slug_graph_receipt: bool,
    #[serde(borrow)]
    output: IncomingCqueryOutput<'a>,
    #[serde(default)]
    configuration_overlay: CommandConfigurationOverlay,
    #[serde(default)]
    bzlmod: BzlmodRequestInputs,
    #[serde(default)]
    repository_environment: RepositoryEnvironmentRequestInputs,
    #[serde(default)]
    distdirs: Vec<String>,
    #[serde(default)]
    repository_cache: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum IncomingCqueryOutput<'a> {
    Label,
    LabelKind,
    StarlarkLabel,
    StarlarkFile {
        #[serde(borrow)]
        name: &'a RawValue,
        #[serde(borrow)]
        source: &'a RawValue,
    },
    Graph,
}

#[derive(Debug)]
pub(super) enum RequestDecodeError {
    Malformed,
    FormatterInput(&'static str),
}

impl IncomingCqueryOutput<'_> {
    fn admit(self) -> Result<CqueryOutput, RequestDecodeError> {
        use RequestDecodeError::FormatterInput;
        use RequestDecodeError::Malformed;
        Ok(match self {
            Self::Label => CqueryOutput::Label,
            Self::LabelKind => CqueryOutput::LabelKind,
            Self::StarlarkLabel => CqueryOutput::StarlarkLabel,
            Self::Graph => CqueryOutput::Graph,
            Self::StarlarkFile { name, source } => {
                let (name_bytes, name_has_nul) =
                    decoded_json_string_shape(name.get()).ok_or(Malformed)?;
                let (source_bytes, _) = decoded_json_string_shape(source.get()).ok_or(Malformed)?;
                if name_bytes == 0 || name_bytes > CQUERY_STARLARK_NAME_MAX_BYTES || name_has_nul {
                    return Err(FormatterInput(
                        "invalid --starlark:file: invalid formatter file name",
                    ));
                }
                if source_bytes > CQUERY_STARLARK_SOURCE_MAX_BYTES {
                    return Err(FormatterInput(
                        "invalid --starlark:file: formatter source byte limit exceeded",
                    ));
                }
                CqueryOutput::StarlarkFile {
                    name: serde_json::from_str(name.get()).map_err(|_| Malformed)?,
                    source: serde_json::from_str(source.get()).map_err(|_| Malformed)?,
                }
            }
        })
    }
}

// RawValue checked the JSON token; count actual UTF-8 bytes, including paired
// UTF-16 escapes, without invoking serde_json's owned/unescape allocation.
fn decoded_json_string_shape(raw: &str) -> Option<(usize, bool)> {
    fn unicode_escape(input: &[u8]) -> Option<(u16, &[u8])> {
        let (digits, rest) = input.split_at_checked(4)?;
        let value = u16::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()?;
        Some((value, rest))
    }

    let mut remaining = raw.strip_prefix('"')?.strip_suffix('"')?.as_bytes();
    let mut bytes = 0;
    let mut has_nul = false;
    while let Some(escape) = remaining.iter().position(|&byte| byte == b'\\') {
        bytes += escape;
        let [_, code, rest @ ..] = &remaining[escape..] else {
            return None;
        };
        remaining = rest;
        if *code != b'u' {
            bytes += 1;
            continue;
        }
        let (unit, rest) = unicode_escape(remaining)?;
        remaining = rest;
        match unit {
            0..=0x7f => {
                has_nul |= unit == 0;
                bytes += 1;
            }
            0x80..=0x7ff => bytes += 2,
            0xd800..=0xdbff => {
                let (low, rest) = unicode_escape(remaining.strip_prefix(b"\\u")?)?;
                if !(0xdc00..=0xdfff).contains(&low) {
                    return None;
                }
                remaining = rest;
                bytes += 4;
            }
            0xdc00..=0xdfff => return None,
            _ => bytes += 3,
        }
    }
    Some((bytes + remaining.len(), has_nul))
}

#[derive(Clone, Copy, Deserialize)]
#[serde(field_identifier, rename_all = "snake_case")]
enum IncomingKind {
    Build,
    Run,
    Query,
    Aquery,
    Cquery,
}

#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "snake_case")]
enum EnvelopeField {
    Kind,
    Request,
    #[serde(other)]
    Other,
}

enum IncomingRequest<'a> {
    Ordinary(DaemonRequest),
    Cquery(IncomingCquery<'a>),
}

struct RequestSeed(IncomingKind);

impl<'de> DeserializeSeed<'de> for RequestSeed {
    type Value = IncomingRequest<'de>;

    fn deserialize<D: de::Deserializer<'de>>(self, decoder: D) -> Result<Self::Value, D::Error> {
        let request = match self.0 {
            IncomingKind::Build => DaemonRequest::Build(BuildRequest::deserialize(decoder)?),
            IncomingKind::Run => DaemonRequest::Run(BuildRequest::deserialize(decoder)?),
            IncomingKind::Query => DaemonRequest::Query(QueryRequest::deserialize(decoder)?),
            IncomingKind::Aquery => DaemonRequest::Aquery(AqueryRequest::deserialize(decoder)?),
            IncomingKind::Cquery => {
                return IncomingCquery::deserialize(decoder).map(IncomingRequest::Cquery);
            }
        };
        Ok(IncomingRequest::Ordinary(request))
    }
}

impl<'de> Deserialize<'de> for IncomingRequest<'de> {
    fn deserialize<D: de::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        struct EnvelopeVisitor;
        impl<'de> de::Visitor<'de> for EnvelopeVisitor {
            type Value = IncomingRequest<'de>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a daemon request envelope")
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let kind = seq
                    .next_element::<IncomingKind>()?
                    .ok_or_else(|| de::Error::missing_field("kind"))?;
                seq.next_element_seed(RequestSeed(kind))?
                    .ok_or_else(|| de::Error::missing_field("request"))
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut kind = None;
                let mut request = None;
                let mut pending = None::<&'de RawValue>;
                while let Some(field) = map.next_key()? {
                    match field {
                        EnvelopeField::Kind => {
                            if kind.is_some() {
                                return Err(de::Error::duplicate_field("kind"));
                            }
                            kind = Some(map.next_value()?);
                        }
                        EnvelopeField::Request => {
                            if request.is_some() || pending.is_some() {
                                return Err(de::Error::duplicate_field("request"));
                            }
                            if let Some(kind) = kind {
                                request = Some(map.next_value_seed(RequestSeed(kind))?);
                            } else {
                                // Preserve either field order without collecting
                                // an owned serde value for a pending request.
                                pending = Some(map.next_value()?);
                            }
                        }
                        EnvelopeField::Other => {
                            map.next_value::<de::IgnoredAny>()?;
                        }
                    }
                }
                let kind = kind.ok_or_else(|| de::Error::missing_field("kind"))?;
                if let Some(request) = request {
                    return Ok(request);
                }
                let pending = pending.ok_or_else(|| de::Error::missing_field("request"))?;
                let mut decoder = serde_json::Deserializer::from_str(pending.get());
                RequestSeed(kind)
                    .deserialize(&mut decoder)
                    .map_err(de::Error::custom)
            }
        }
        decoder.deserialize_struct("DaemonRequest", &["kind", "request"], EnvelopeVisitor)
    }
}

#[test]
fn cquery_receipt_flag_survives_the_socket_decoder() {
    for (field, expected) in [("", false), (r#","slug_graph_receipt":true"#, true)] {
        let json = format!(
            r#"{{"kind":"cquery","request":{{"expression":"deps(//app/slug_cli_v2:slug)","output":"graph"{field}}}}}"#
        );
        let DaemonRequest::Cquery(request) = decode_request(&json).unwrap() else {
            panic!("expected cquery");
        };
        assert_eq!(request.slug_graph_receipt, expected);
    }
}

pub(super) fn decode_request(input: &str) -> Result<DaemonRequest, RequestDecodeError> {
    match serde_json::from_str(input).map_err(|_| RequestDecodeError::Malformed)? {
        IncomingRequest::Ordinary(request) => Ok(request),
        IncomingRequest::Cquery(request) => Ok(DaemonRequest::Cquery(CqueryRequest {
            expression: request.expression,
            include_implicit: request.include_implicit,
            include_tool: request.include_tool,
            slug_graph_receipt: request.slug_graph_receipt,
            output: request.output.admit()?,
            configuration_overlay: request.configuration_overlay,
            bzlmod: request.bzlmod,
            repository_environment: request.repository_environment,
            distdirs: request.distdirs,
            repository_cache: request.repository_cache,
        })),
    }
}
