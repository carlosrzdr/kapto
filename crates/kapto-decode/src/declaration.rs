// SPDX-License-Identifier: Apache-2.0

//! A stream's decoder as declared: any kind, compiled, described and stored
//! the same way.

use std::collections::BTreeMap;

use kapto_core::{ErrorCode, KaptoError};

use crate::Decoder;
use crate::cdr::CdrLayout;
use crate::field::FieldDescription;
use crate::layout::StructLayout;
use crate::path::{PathField, PathFormat, PathLayout};
use crate::schema::{
    CDR_ENCODING, FIELDS_METADATA, JSON_ENCODING, ROS2MSG_ENCODING, STRUCT_ENCODING,
    path_fields_from_json, path_fields_json,
};

/// How a stream's payloads decode into named values.
#[derive(Clone, Debug, PartialEq)]
pub enum DecoderDeclaration {
    /// A fixed binary layout (`kind = "struct"`).
    Struct(StructLayout),
    /// JSON or MessagePack, each field found by its path (`kind = "json"`
    /// or `"msgpack"`).
    Path(PathLayout),
    /// ROS 2 messages of one type, each field found by its path
    /// (`kind = "cdr"`).
    Cdr(CdrLayout),
}

/// A decoder as it is stored with its stream's channel in a recording, so
/// the recording decodes without the configuration it was made with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredDecoder {
    /// The channel's message encoding: how its payloads are laid out.
    pub message_encoding: &'static str,
    /// Its schema; none for payloads that describe themselves (JSON).
    pub schema: Option<StoredSchema>,
    /// What the channel's metadata holds besides.
    pub channel_metadata: BTreeMap<String, String>,
}

/// A channel's schema, as a decoder is stored in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredSchema {
    /// Its name.
    pub name: String,
    /// The format of `data`.
    pub encoding: &'static str,
    /// The schema itself.
    pub data: Vec<u8>,
}

impl DecoderDeclaration {
    /// Checks the declaration and compiles it into a decoder for a stream
    /// whose messages are at most `max_message_bytes` long. A struct layout
    /// is bounded by its own fields' bytes instead, checked against the
    /// stream's size where the stream is declared.
    ///
    /// # Errors
    ///
    /// Every problem found, each `decoder.invalid_layout`,
    /// `decoder.too_many_values` for a layout by path with more values than
    /// `max_message_bytes`, or `decoder.invalid_schema` for a ROS 2
    /// definition that can't be read.
    pub fn compile(&self, max_message_bytes: usize) -> Result<Box<dyn Decoder>, Vec<KaptoError>> {
        match self {
            Self::Struct(layout) => Ok(Box::new(layout.compile()?)),
            Self::Path(layout) => Ok(Box::new(layout.compile(max_message_bytes)?)),
            Self::Cdr(layout) => Ok(Box::new(layout.compile(max_message_bytes)?)),
        }
    }

    /// The fields it produces, in output order, without compiling it.
    #[must_use]
    pub fn fields(&self) -> Vec<FieldDescription> {
        let by_path = |fields: &[PathField]| {
            fields
                .iter()
                .map(|field| FieldDescription {
                    name: field.name.clone(),
                    unit: field.unit.clone(),
                    count: field.count,
                    ty: field.ty,
                })
                .collect()
        };
        match self {
            Self::Struct(layout) => layout
                .fields
                .iter()
                .map(|field| FieldDescription {
                    name: field.name.clone(),
                    unit: field.unit.clone(),
                    count: field.count,
                    ty: field.ty,
                })
                .collect(),
            Self::Path(layout) => by_path(&layout.fields),
            Self::Cdr(layout) => by_path(&layout.fields),
        }
    }

    /// How it is stored with the channel of the stream named `stream`. Kapto's
    /// own kinds store the whole declaration as the schema, named after the
    /// stream; a ROS 2 stream stores its type's definition as rosbag2 does,
    /// and its fields in the channel's metadata; a JSON stream has MCAP's
    /// own encoding and no schema, its fields in the channel's metadata.
    #[must_use]
    pub fn stored(&self, stream: &str) -> StoredDecoder {
        let own = |encoding: &'static str, json: String| StoredDecoder {
            message_encoding: encoding,
            schema: Some(StoredSchema {
                name: stream.to_owned(),
                encoding,
                data: json.into_bytes(),
            }),
            channel_metadata: BTreeMap::new(),
        };
        let fields = |fields: &[PathField]| {
            BTreeMap::from([(FIELDS_METADATA.to_owned(), path_fields_json(fields))])
        };
        match self {
            Self::Struct(layout) => own(STRUCT_ENCODING, layout.to_schema_json()),
            Self::Path(layout) if layout.format == PathFormat::Json => StoredDecoder {
                message_encoding: JSON_ENCODING,
                schema: None,
                channel_metadata: fields(&layout.fields),
            },
            Self::Path(layout) => own(layout.format.encoding(), layout.to_schema_json()),
            Self::Cdr(layout) => StoredDecoder {
                message_encoding: CDR_ENCODING,
                schema: Some(StoredSchema {
                    name: layout.type_name.clone(),
                    encoding: ROS2MSG_ENCODING,
                    data: layout.definition.clone().into_bytes(),
                }),
                channel_metadata: fields(&layout.fields),
            },
        }
    }

    /// The declaration stored with a channel: its message encoding, its
    /// schema's name, encoding and data if it has one, and its metadata.
    /// `None` if it isn't stored in a way Kapto reads. A ROS 2 or JSON
    /// channel without Kapto's fields (one recorded by another tool) decodes
    /// into no values.
    ///
    /// # Errors
    ///
    /// `decoder.invalid_schema` if the schema or the fields aren't valid.
    pub fn from_stored(
        message_encoding: &str,
        schema: Option<(&str, &str, &[u8])>,
        channel_metadata: &BTreeMap<String, String>,
    ) -> Option<Result<Self, KaptoError>> {
        let stored_fields = || {
            channel_metadata
                .get(FIELDS_METADATA)
                .map_or_else(|| Ok(Vec::new()), |json| path_fields_from_json(json))
        };
        if message_encoding == JSON_ENCODING {
            return Some(stored_fields().map(|fields| {
                Self::Path(PathLayout {
                    format: PathFormat::Json,
                    fields,
                })
            }));
        }
        let (schema_name, schema_encoding, data) = schema?;
        let format = PathFormat::from_encoding(schema_encoding);
        let known = [STRUCT_ENCODING, ROS2MSG_ENCODING];
        if format.is_none() && !known.contains(&schema_encoding) {
            return None;
        }
        let text = match std::str::from_utf8(data) {
            Ok(text) => text,
            Err(error) => {
                return Some(Err(
                    KaptoError::new(ErrorCode::DecoderInvalidSchema).detail(error.to_string())
                ));
            }
        };
        Some(match format {
            Some(format) => PathLayout::from_schema_json(format, text).map(Self::Path),
            None if schema_encoding == ROS2MSG_ENCODING => stored_fields().map(|fields| {
                Self::Cdr(CdrLayout {
                    type_name: schema_name.to_owned(),
                    definition: text.to_owned(),
                    fields,
                })
            }),
            None => StructLayout::from_schema_json(text).map(Self::Struct),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::{ScalarType, Value};
    use crate::layout::FieldSpec;
    use crate::path::PathField;

    fn joint_state() -> CdrLayout {
        CdrLayout {
            type_name: "sensor_msgs/msg/JointState".to_owned(),
            definition: "float64[] position\n".to_owned(),
            fields: vec![PathField {
                count: 2,
                ..PathField::new("position", "position", ScalarType::F64)
            }],
        }
    }

    fn read_back(stored: &StoredDecoder) -> Option<Result<DecoderDeclaration, KaptoError>> {
        let schema = stored.schema.as_ref().map(|schema| {
            (
                schema.name.as_str(),
                schema.encoding,
                schema.data.as_slice(),
            )
        });
        DecoderDeclaration::from_stored(stored.message_encoding, schema, &stored.channel_metadata)
    }

    #[test]
    fn every_kind_is_stored_and_read_back_from_its_channel() {
        let declarations = [
            DecoderDeclaration::Struct(StructLayout {
                fields: vec![FieldSpec::new("a", ScalarType::U8, 0)],
            }),
            DecoderDeclaration::Path(PathLayout {
                format: PathFormat::Json,
                fields: vec![PathField::new("a", "a", ScalarType::U8)],
            }),
            DecoderDeclaration::Path(PathLayout {
                format: PathFormat::MsgPack,
                fields: vec![PathField::new("a", "b.c", ScalarType::F64)],
            }),
            DecoderDeclaration::Cdr(joint_state()),
        ];
        for declaration in declarations {
            let stored = declaration.stored("arm");
            assert_eq!(read_back(&stored).unwrap().unwrap(), declaration);
        }
        let unknown = BTreeMap::new();
        let schema = |encoding, data: &'static [u8]| Some(("arm", encoding, data));
        assert!(
            DecoderDeclaration::from_stored("protobuf", schema("protobuf", b""), &unknown)
                .is_none()
        );
        assert!(DecoderDeclaration::from_stored("kapto.raw", None, &unknown).is_none());
        let error = DecoderDeclaration::from_stored(
            STRUCT_ENCODING,
            schema(STRUCT_ENCODING, &[0xff]),
            &unknown,
        )
        .unwrap()
        .unwrap_err();
        assert_eq!(error.code(), ErrorCode::DecoderInvalidSchema);
    }

    #[test]
    fn a_json_stream_is_stored_as_mcap_s_json_without_a_schema_its_fields_beside() {
        let layout = PathLayout {
            format: PathFormat::Json,
            fields: vec![PathField::new("a", "b.c", ScalarType::F64)],
        };
        let stored = DecoderDeclaration::Path(layout).stored("arm");
        assert_eq!((stored.message_encoding, &stored.schema), ("json", &None));
        assert_eq!(
            stored.channel_metadata[FIELDS_METADATA],
            r#"{"fields":[{"name":"a","type":"f64","path":"b.c","count":1,"scale":null,"unit":null}]}"#
        );
        // Recorded by another tool, without Kapto's fields: no values.
        let Some(Ok(DecoderDeclaration::Path(none))) =
            DecoderDeclaration::from_stored("json", None, &BTreeMap::new())
        else {
            panic!("a json channel reads as a JSON stream");
        };
        assert_eq!((none.format, none.fields), (PathFormat::Json, vec![]));
        let broken = BTreeMap::from([(FIELDS_METADATA.to_owned(), "[".to_owned())]);
        let error = DecoderDeclaration::from_stored("json", None, &broken)
            .unwrap()
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::DecoderInvalidSchema);
    }

    #[test]
    fn a_ros_2_stream_is_stored_as_rosbag2_stores_its_type_with_kapto_s_fields_beside() {
        let stored = DecoderDeclaration::Cdr(joint_state()).stored("arm");
        assert_eq!(
            (stored.message_encoding, stored.schema),
            (
                "cdr",
                Some(StoredSchema {
                    name: "sensor_msgs/msg/JointState".to_owned(),
                    encoding: "ros2msg",
                    data: b"float64[] position\n".to_vec(),
                })
            )
        );
        let stored = DecoderDeclaration::Cdr(joint_state()).stored("arm");
        assert_eq!(
            stored.channel_metadata[FIELDS_METADATA],
            r#"{"fields":[{"name":"position","type":"f64","path":"position","count":2,"scale":null,"unit":null}]}"#
        );
        // Recorded by another tool, without Kapto's fields: no values.
        let without = StoredDecoder {
            channel_metadata: BTreeMap::new(),
            ..stored.clone()
        };
        let Some(Ok(DecoderDeclaration::Cdr(layout))) = read_back(&without) else {
            panic!("a ros2msg channel reads as a ROS 2 stream");
        };
        assert_eq!(layout.fields, []);
        let broken = StoredDecoder {
            channel_metadata: BTreeMap::from([(FIELDS_METADATA.to_owned(), "[".to_owned())]),
            ..stored
        };
        let error = read_back(&broken).unwrap().unwrap_err();
        assert_eq!(error.code(), ErrorCode::DecoderInvalidSchema);
    }

    #[test]
    fn a_compiled_declaration_decodes_and_describes_its_fields() {
        let declaration = DecoderDeclaration::Path(PathLayout {
            format: PathFormat::Json,
            fields: vec![PathField {
                unit: Some("m".to_owned()),
                ..PathField::new("height", "pose.z", ScalarType::F64)
            }],
        });
        let decoder = declaration.compile(1).unwrap();
        assert_eq!(decoder.fields(), declaration.fields());
        let mut out = [Value::default()];
        decoder.decode(br#"{"pose":{"z":1.5}}"#, &mut out).unwrap();
        assert_eq!(out, [Value::Float(1.5)]);
    }
}
