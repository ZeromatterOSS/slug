//! Borrowed provider projection and bounded error-only class diagnostics.
use slug_build_api_v2::ProviderIdentity;
use slug_build_api_v2::published_value::PublishedProviderIdentity;
use slug_build_api_v2::published_value::PublishedProviderNames;

use super::*;

pub(in super::super) fn provider_fields<'v>(
    value: Value<'v>,
) -> Option<(ProviderIdentity, Vec<(CompactString, Value<'v>)>)> {
    if let Some(fields) = slug_loading_v2::provider::StarlarkToolchainInfo::fields_from_value(value)
    {
        return Some((ProviderIdentity::builtin("ToolchainInfo"), fields));
    }
    slug_loading_v2::provider::starlark_user_provider_fields(value)
        .map(|(id, fields)| (ProviderIdentity::user(id), fields))
}
/// Diagnostic prefix only: stop before Debug enters any object's fields.
/// This distinguishes concrete wrapper classes without printing captures/code.
pub(super) fn bounded_value_class(value: Value<'_>) -> String {
    struct Prefix(String);
    impl std::fmt::Write for Prefix {
        fn write_str(&mut self, text: &str) -> std::fmt::Result {
            for ch in text.chars() {
                if matches!(ch, '{' | '"' | '\'') || self.0.len() + ch.len_utf8() > 160 {
                    return Err(std::fmt::Error);
                }
                self.0.push(ch);
            }
            Ok(())
        }
    }
    let mut prefix = Prefix(String::new());
    let _ = std::fmt::write(&mut prefix, format_args!("{value:?}"));
    prefix.0
}

pub(super) fn host_error(message: String) -> starlark::Error {
    starlark::Error::new_other(std::io::Error::other(message))
}

/// Header borrows actual fields; no Vec snapshot is built before membership caps.
pub(super) fn provider_header(
    value: Value<'_>,
) -> Option<(
    PublishedProviderIdentity,
    usize,
    bool,
    Option<&slug_build_api_v2::FilesToRunProvider>,
    Option<PublishedProviderNames>,
)> {
    if let Some(header) = slug_loading_v2::provider::provider_instance_header(value) {
        let identity = match header.identity {
            slug_loading_v2::provider::ProviderInstanceIdentityRef::User(id) => {
                ProviderIdentity::user(id.clone()).into()
            }
            slug_loading_v2::provider::ProviderInstanceIdentityRef::Builtin(id) => {
                PublishedProviderIdentity::Builtin(id)
            }
        };
        let names = header
            .field_names
            .cloned()
            .map(PublishedProviderNames::from)
            .or_else(|| {
                let (schema, fields) = header.field_selection.filter(|_| header.len >= 2)?;
                PublishedProviderNames::from_schema(schema.clone(), fields)
            });
        return Some((identity, header.len, header.has_schema, None, names));
    }
    crate::analysis_value::published::provider_header(value)
        .map(|(id, len, hidden, names)| (id, len, false, hidden, names.cloned().map(Into::into)))
}
pub(super) use crate::analysis_value::published::visit_original_provider_fields as visit_provider_fields;
