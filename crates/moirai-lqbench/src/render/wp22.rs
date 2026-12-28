//! Test-side reference format binding for the scoped WP-22 success cases.

mod carrier;
mod json;
mod paired;
mod source;

use carrier::ReferenceSuccess;

const JSON_WRITER: Option<fn(&ReferenceSuccess) -> String> = Some(json::render);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    Text,
    JsonV1,
}

#[derive(Debug, PartialEq, Eq)]
enum FormatError {
    UnsupportedFormat(Format),
}

fn request(input: &ReferenceSuccess, format: Format) -> Result<String, FormatError> {
    match format {
        Format::Text => Ok(super::render_for_read(input.text(), input.recompute())),
        Format::JsonV1 => JSON_WRITER
            .map(|writer| writer(input))
            .ok_or(FormatError::UnsupportedFormat(format)),
    }
}
