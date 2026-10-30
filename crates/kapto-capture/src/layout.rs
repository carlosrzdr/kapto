// SPDX-License-Identifier: Apache-2.0

//! A stream's layout as a recording stores it in its channel, so the
//! recording can be decoded without its `streams.toml`, and read back from
//! there: what `kapto decode`, the quality checks and a replay of a
//! recording without stream declarations go by.

use std::collections::BTreeMap;
use std::path::Path;

use kapto_config::{DecoderDeclaration, StreamDeclaration};
use kapto_core::KaptoError;
use kapto_decode::{CDR_ENCODING, ROS2MSG_ENCODING, StoredSchema, TOPIC_METADATA};

use crate::reader::{RecordedSchema, is_kapto_channel, recorded_channels};
use crate::writer::ChannelSchema;

impl From<StoredSchema> for RecordedSchema {
    /// A decoder's schema as a recording stores it.
    fn from(schema: StoredSchema) -> Self {
        Self {
            name: schema.name,
            encoding: schema.encoding.to_owned(),
            data: schema.data,
        }
    }
}

/// The schema stored with a stream's channel: its decoder's; for a ROS 2
/// topic without one, the topic's type and definition as rosbag2 stores them,
/// so ROS 2's tools read it, with no fields of Kapto's; none otherwise. A
/// topic's channel also names the topic, as the channel is named after the
/// stream.
#[must_use]
pub fn stored_schema(declaration: &StreamDeclaration) -> Option<ChannelSchema> {
    let mut schema = match (&declaration.decoder, &declaration.ros2) {
        (Some(decoder), _) => {
            let stored = decoder.stored(declaration.id.as_str());
            ChannelSchema {
                message_encoding: stored.message_encoding.to_owned(),
                schema: stored.schema.map(RecordedSchema::from),
                metadata: stored.channel_metadata,
            }
        }
        (None, Some(topic)) => ChannelSchema {
            message_encoding: CDR_ENCODING.to_owned(),
            schema: Some(RecordedSchema {
                name: topic.message_type.clone(),
                encoding: ROS2MSG_ENCODING.to_owned(),
                data: topic.definition.clone().into_bytes(),
            }),
            metadata: BTreeMap::new(),
        },
        (None, None) => return None,
    };
    if let Some(topic) = &declaration.ros2 {
        schema
            .metadata
            .insert(TOPIC_METADATA.to_owned(), topic.topic.clone());
    }
    Some(schema)
}

/// The streams of the recording at `recording` by the layouts stored in
/// their channels, for one that carries no stream declarations, as one
/// recorded without a package beside other files: each channel's, with the
/// decoder its stored schema gives, or none.
///
/// # Errors
///
/// `recording.unreadable` if the recording can't be read.
pub fn stored_streams(recording: &Path) -> Result<Vec<StreamDeclaration>, KaptoError> {
    Ok(recorded_channels(recording)?
        .into_iter()
        .map(|summary| summary.channel)
        .filter(|channel| !is_kapto_channel(&channel.topic))
        .filter_map(|channel| {
            let decoder = DecoderDeclaration::from_stored(
                &channel.message_encoding,
                channel.schema(),
                &channel.metadata,
            )
            .and_then(Result::ok);
            Some(StreamDeclaration {
                id: channel.topic.parse().ok()?,
                rate_hz: None,
                sequence: None,
                loss_settle_ms: None,
                max_message_bytes: None,
                pre_roll: None,
                post_roll: None,
                udp: None,
                tcp: None,
                ros2: None,
                decoder,
                camera: None,
            })
        })
        .collect())
}
