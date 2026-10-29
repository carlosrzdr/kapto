// SPDX-License-Identifier: Apache-2.0

//! The newest messages of each stream whose messages are kept for late
//! subscribers, such as a ROS 2 robot's fixed transforms on `/tf_static`,
//! so that every episode starts with them, however long after they were
//! sent it begins.
//!
//! The writer thread keeps them as it takes each batch, while an episode is
//! recorded and while capture idles between episodes. Each of a stream's
//! publishers keeps its own, as ROS 2 keeps them for a late subscriber:
//! several nodes may each publish their fixed transforms on `/tf_static`,
//! and one's newest never pushes out another's, for as many publishers as
//! are told apart: a ninth takes the place of the one heard from least
//! recently, which the transport says, that one's kept messages giving way
//! to the new one's as it sends them. Their memory
//! is set aside
//! once, for as many messages per publisher as the stream's subscription
//! keeps; keeping one is a copy into it, the publisher's oldest giving way
//! to its newest.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use kapto_core::RecvTime;

use crate::batch::{Batch, StreamIndex};
use crate::loss::PUBLISHERS;

/// One stream whose messages are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeptStream {
    /// The stream.
    pub stream: StreamIndex,
    /// How many of its newest messages are kept, per publisher.
    pub depth: usize,
    /// The largest message it sends, in bytes.
    pub max_message_len: usize,
}

/// The newest messages of each kept stream.
#[derive(Debug, Default)]
pub struct Kept {
    /// By stream index, its place in `streams`, if it is kept.
    by_stream: Box<[Option<usize>]>,
    streams: Vec<Slots>,
    held: KeptHeld,
    /// How many messages were kept so far: each one's place in that order,
    /// to give those received in the same batch in the order they came.
    count: u64,
}

/// Which streams have a message kept, read from other threads than the
/// writer's: pre-flight, which passes a kept stream once it has one.
#[derive(Clone, Debug, Default)]
pub struct KeptHeld(Arc<[AtomicBool]>);

impl KeptHeld {
    /// Whether a message of `stream` is kept.
    #[must_use]
    pub fn has(&self, stream: StreamIndex) -> bool {
        self.0
            .get(usize::from(stream))
            .is_some_and(|held| held.load(Ordering::Relaxed))
    }
}

/// A stream's kept messages, by the place of the publisher that sent them,
/// in the order the stream's publishers were first heard.
#[derive(Debug)]
struct Slots {
    stream: StreamIndex,
    publishers: [Ring; PUBLISHERS],
}

/// One publisher's newest messages.
#[derive(Debug)]
struct Ring {
    messages: Box<[Message]>,
    /// Where the next message goes.
    next: usize,
    /// How many are kept so far, up to `messages.len()`.
    held: usize,
}

impl Ring {
    /// Its `offset`th message kept, oldest first.
    fn get(&self, offset: usize) -> Option<&Message> {
        let depth = self.messages.len();
        let oldest = (self.next + depth - self.held) % depth;
        (offset < self.held).then(|| &self.messages[(oldest + offset) % depth])
    }
}

#[derive(Debug)]
struct Message {
    data: Box<[u8]>,
    len: usize,
    received: RecvTime,
    source_time: Option<u64>,
    /// Its place among every message kept.
    order: u64,
}

/// A message kept, as it was received.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeptMessage<'a> {
    /// Its stream.
    pub stream: StreamIndex,
    /// Its payload, as received.
    pub payload: &'a [u8],
    /// When Kapto received it.
    pub received: RecvTime,
    /// The time its source gave it, in nanoseconds since the Unix epoch.
    pub source_time: Option<u64>,
}

impl Kept {
    /// Sets aside the memory for `streams`, each of `depth` messages for
    /// each of as many publishers as are told apart.
    #[must_use]
    pub fn new(streams: &[KeptStream]) -> Self {
        let count = streams
            .iter()
            .map(|kept| usize::from(kept.stream) + 1)
            .max()
            .unwrap_or(0);
        let mut by_stream = vec![None; count].into_boxed_slice();
        let streams: Vec<Slots> = streams
            .iter()
            .enumerate()
            .map(|(place, kept)| {
                by_stream[usize::from(kept.stream)] = Some(place);
                Slots {
                    stream: kept.stream,
                    publishers: std::array::from_fn(|_| Ring {
                        messages: (0..kept.depth.max(1))
                            .map(|_| Message {
                                data: vec![0; kept.max_message_len].into_boxed_slice(),
                                len: 0,
                                received: RecvTime::from_nanos(0),
                                source_time: None,
                                order: 0,
                            })
                            .collect(),
                        next: 0,
                        held: 0,
                    }),
                }
            })
            .collect();
        let held = KeptHeld((0..count).map(|_| AtomicBool::new(false)).collect());
        Self {
            by_stream,
            streams,
            held,
            count: 0,
        }
    }

    /// Which streams have a message kept, as it changes.
    #[must_use]
    pub fn held(&self) -> KeptHeld {
        self.held.clone()
    }

    /// The bytes set aside for every kept stream's messages, each
    /// publisher's slots and what is noted of each.
    #[must_use]
    pub fn memory_bytes(&self) -> usize {
        self.streams
            .iter()
            .flat_map(|slots| &slots.publishers)
            .flat_map(|ring| &ring.messages)
            .map(|message| message.data.len() + size_of::<Message>())
            .sum()
    }

    /// The streams whose messages are kept, in the order given.
    pub fn streams(&self) -> impl Iterator<Item = StreamIndex> + '_ {
        self.streams.iter().map(|slots| slots.stream)
    }

    /// Whether no stream's messages are kept.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.streams.is_empty()
    }

    /// Keeps each message of `batch` whose stream is kept, among its
    /// publisher's.
    pub fn keep(&mut self, batch: &Batch) {
        if self.streams.is_empty() {
            return;
        }
        for (index, (stream, payload)) in batch.messages().enumerate() {
            let Some(Some(place)) = self.by_stream.get(usize::from(stream)) else {
                continue;
            };
            let Some(ring) = self.streams[*place]
                .publishers
                .get_mut(usize::from(batch.publisher(index)))
            else {
                continue;
            };
            let message = &mut ring.messages[ring.next];
            // Its slots are those of the ring its stream goes through, so a
            // message in a batch always fits; never written past them.
            debug_assert!(
                payload.len() <= message.data.len(),
                "a kept slot smaller than its ring's"
            );
            let len = payload.len().min(message.data.len());
            message.data[..len].copy_from_slice(&payload[..len]);
            message.len = len;
            message.received = batch.recv_time();
            message.source_time = batch.source_time(index);
            message.order = self.count;
            self.count += 1;
            ring.next = (ring.next + 1) % ring.messages.len();
            if ring.held == 0
                && let Some(held) = self.held.0.get(usize::from(stream))
            {
                held.store(true, Ordering::Relaxed);
            }
            ring.held = (ring.held + 1).min(ring.messages.len());
        }
    }

    /// Every message kept, stream by stream in the order given, each
    /// stream's oldest first whichever publisher sent it, and those received
    /// at once in the order they came.
    pub fn messages(&self) -> impl Iterator<Item = KeptMessage<'_>> {
        self.streams.iter().flat_map(|slots| {
            // How many of each publisher's are given so far: the next one
            // given is the oldest of those left.
            let mut given = [0; PUBLISHERS];
            std::iter::from_fn(move || {
                let (publisher, message) = slots
                    .publishers
                    .iter()
                    .zip(given)
                    .enumerate()
                    .filter_map(|(publisher, (ring, given))| Some((publisher, ring.get(given)?)))
                    .min_by_key(|(_, message)| (message.received, message.order))?;
                given[publisher] += 1;
                Some(KeptMessage {
                    stream: slots.stream,
                    payload: &message.data[..message.len],
                    received: message.received,
                    source_time: message.source_time,
                })
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch(at: u64, messages: &[(StreamIndex, &[u8])]) -> Batch {
        let mut batch = Batch::new(8, 16);
        batch.set_recv_time(RecvTime::from_nanos(at));
        for (stream, payload) in messages {
            assert!(batch.push(*stream, payload));
        }
        batch
    }

    fn kept(kept: &Kept) -> Vec<(StreamIndex, Vec<u8>, u64)> {
        kept.messages()
            .map(|message| {
                (
                    message.stream,
                    message.payload.to_vec(),
                    message.received.as_nanos(),
                )
            })
            .collect()
    }

    #[test]
    fn only_kept_streams_newest_messages_are_kept_oldest_first() {
        let mut store = Kept::new(&[
            KeptStream {
                stream: 2,
                depth: 2,
                max_message_len: 16,
            },
            KeptStream {
                stream: 0,
                depth: 1,
                max_message_len: 16,
            },
        ]);
        let held = store.held();
        assert!(!held.has(2));
        store.keep(&batch(10, &[(1, b"moving"), (2, b"camera"), (0, b"map")]));
        assert!(held.has(2) && held.has(0) && !held.has(1));
        assert_eq!(
            kept(&store),
            [(2, b"camera".to_vec(), 10), (0, b"map".to_vec(), 10)]
        );
        store.keep(&batch(20, &[(2, b"gripper"), (2, b"lidar"), (0, b"map2")]));
        assert_eq!(
            kept(&store),
            [
                (2, b"gripper".to_vec(), 20),
                (2, b"lidar".to_vec(), 20),
                (0, b"map2".to_vec(), 20)
            ]
        );
    }

    #[test]
    fn each_publisher_keeps_its_own_newest_and_all_are_given_oldest_first() {
        let mut store = Kept::new(&[KeptStream {
            stream: 0,
            depth: 1,
            max_message_len: 16,
        }]);
        let from = |at, messages: &[(u8, &[u8])]| {
            let mut batch = Batch::new(8, 16);
            batch.set_recv_time(RecvTime::from_nanos(at));
            for (publisher, payload) in messages {
                let publication = crate::Publication {
                    publisher: *publisher,
                    number: 0,
                };
                assert!(batch.push_from_publisher(0, payload, 1, publication));
            }
            batch
        };
        // Two nodes each send their fixed transforms once, then the first
        // sends its again: the second's are still kept, and given first.
        store.keep(&from(10, &[(0, b"base")]));
        store.keep(&from(20, &[(1, b"camera")]));
        store.keep(&from(30, &[(0, b"base2")]));
        assert_eq!(
            kept(&store),
            [(0, b"camera".to_vec(), 20), (0, b"base2".to_vec(), 30)]
        );
        // Received at once, a later publisher's first: given as they came,
        // not by the publishers' places.
        store.keep(&from(40, &[(1, b"camera3"), (0, b"base3")]));
        assert_eq!(
            kept(&store),
            [(0, b"camera3".to_vec(), 40), (0, b"base3".to_vec(), 40)]
        );
    }

    #[test]
    fn the_memory_set_aside_is_each_publishers_slots_of_each_kept_stream() {
        assert_eq!(Kept::new(&[]).memory_bytes(), 0);
        let kept = Kept::new(&[KeptStream {
            stream: 3,
            depth: 2,
            max_message_len: 1024,
        }]);
        let slots = 2 * PUBLISHERS;
        assert_eq!(
            kept.memory_bytes(),
            slots * (1024 + size_of::<Message>()),
            "a 1 KiB slot and its notes for each of two messages per publisher"
        );
        assert_eq!(kept.streams().collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn nothing_is_kept_without_kept_streams_or_before_a_message_arrives() {
        let mut none = Kept::new(&[]);
        assert!(none.is_empty());
        none.keep(&batch(10, &[(0, b"moving")]));
        assert_eq!(none.messages().count(), 0);
        let waiting = Kept::new(&[KeptStream {
            stream: 0,
            depth: 3,
            max_message_len: 16,
        }]);
        assert_eq!(waiting.messages().count(), 0);
    }
}
