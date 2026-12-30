//! Only the parent launches the renderer. No listener, network endpoint or
//! user-selectable executable participates in the command channel.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{self, BufRead, Write};

pub const RENDERER_ARG: &str = "--oc2-gpui-renderer";

#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub command: String,
    pub args: Value,
}

/// Diagnostic frames share the private renderer pipe, but never enter the
/// command dispatcher or wait for a reply. They contain no catalog data.
pub const CATALOG_DETAIL_TRACE: &str = "renderer_catalog_detail";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogDetailKind {
    Mod,
    Map,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogDetailStage {
    Expand,
    SelectInstall,
    SelectInfo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogDetailTrace {
    pub kind: CatalogDetailKind,
    pub stage: CatalogDetailStage,
}

impl CatalogDetailTrace {
    pub fn into_request(self) -> Request {
        Request {
            id: 0,
            command: CATALOG_DETAIL_TRACE.into(),
            args: serde_json::json!(self),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Message {
    Reply {
        id: u64,
        result: Result<Value, String>,
    },
    Progress {
        id: u64,
        value: Value,
    },
    Event {
        name: String,
        value: Value,
    },
}

pub fn write_frame(writer: &mut impl Write, frame: &impl Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut *writer, frame)?;
    writer.write_all(b"\n")?;
    writer.flush()
}

pub fn read_frame<T: serde::de::DeserializeOwned>(reader: &mut impl BufRead) -> io::Result<T> {
    let mut bytes = Vec::new();
    if reader.read_until(b'\n', &mut bytes)? == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(serde_json::from_slice(&bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn concurrent_requests_preserve_ids_and_multiline_content() {
        let mut pipe = vec![];
        for id in [2, 1] {
            write_frame(
                &mut pipe,
                &Request {
                    id,
                    command: "save_mod_config".into(),
                    args: json!({"content":"示例\n\r\n=1"}),
                },
            )
            .unwrap();
        }
        let mut reader = pipe.as_slice();
        for id in [2, 1] {
            let frame: Request = read_frame(&mut reader).unwrap();
            assert_eq!(frame.id, id);
            assert_eq!(frame.args["content"], "示例\n\r\n=1");
        }
        assert!(read_frame::<Request>(&mut reader).is_err());
    }
}
