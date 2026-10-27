// SPDX-License-Identifier: Apache-2.0

//! A page's share of cameras' pictures. The bridge sends each page at most
//! so many pictures a second across the cameras it shows, each an even
//! share no more than each camera's own cap, so more cameras mean fewer
//! pictures of each rather than the robot's frames waiting behind them on
//! the page's connection. Until a camera's share allows another picture
//! only its newest waits, the page always getting the newest and never a
//! backlog. A camera the page says it doesn't draw is sent nothing and
//! takes no share.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use tungstenite::Bytes;

/// How many pictures a page is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageShare {
    /// Pictures a second for all of a page's cameras together.
    pub pictures_per_second: u32,
    /// Pictures a second, at most, of any one camera.
    pub camera_max_fps: u32,
}

impl Default for PageShare {
    fn default() -> Self {
        Self {
            pictures_per_second: 60,
            camera_max_fps: 30,
        }
    }
}

impl PageShare {
    /// The time between two pictures of one camera to a page that shows
    /// `cameras`: an even share, never above the camera's own cap.
    #[must_use]
    pub fn interval(self, cameras: usize) -> Duration {
        let cameras = u32::try_from(cameras.max(1)).unwrap_or(u32::MAX);
        let each = (self.pictures_per_second / cameras)
            .min(self.camera_max_fps)
            .max(1);
        Duration::from_secs(1) / each
    }
}

/// How long a picture may wait due, untaken, before its page is called
/// slow: a page's thread looks for pictures between frames, or every few
/// tens of milliseconds without them.
const SLOW: Duration = Duration::from_millis(100);

/// What became of a picture offered to a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offered {
    /// It waits for its camera's share; nothing was waiting before.
    Waits,
    /// It replaced a picture of its camera waiting for its share: thinned.
    Thinned,
    /// It replaced a picture that had been due for longer than a page
    /// takes to look: the page is slow, and missed it.
    Dropped,
    /// The page doesn't draw its camera, so it isn't kept.
    Unshown,
}

/// What became of one camera's pictures for one page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageCounts {
    /// Pictures taken to be sent to the page.
    pub sent: u64,
    /// Pictures held back for the camera's share, a newer one sent instead.
    pub thinned: u64,
    /// Pictures the page was too slow for, and missed.
    pub dropped: u64,
}

/// One page's pictures waiting for their camera's share.
#[derive(Debug)]
pub struct Waiting {
    share: PageShare,
    /// The cameras the page may show, by their stream.
    cameras: Vec<u16>,
    /// The time between two pictures of one camera it shows.
    interval: Duration,
    /// Each camera's newest, with when it was offered.
    newest: BTreeMap<u16, (Bytes, Instant)>,
    /// When each camera's next picture is due, once one was taken.
    due: BTreeMap<u16, Instant>,
    /// How wide, in device pixels, the page draws each camera, once it has
    /// said; 0 for one it doesn't draw.
    widths: BTreeMap<u16, u32>,
    /// What became of each camera's pictures for the page.
    counts: BTreeMap<u16, PageCounts>,
}

impl Waiting {
    /// Nothing waiting, `cameras` sharing the page's pictures by `share`:
    /// all of them, until the page says which it draws.
    #[must_use]
    pub fn new(share: PageShare, cameras: Vec<u16>) -> Self {
        Self {
            interval: share.interval(cameras.len()),
            share,
            cameras,
            newest: BTreeMap::new(),
            due: BTreeMap::new(),
            widths: BTreeMap::new(),
            counts: BTreeMap::new(),
        }
    }

    /// What became of each camera's pictures for the page, by its stream:
    /// only cameras offered one.
    #[must_use]
    pub fn counts(&self) -> &BTreeMap<u16, PageCounts> {
        &self.counts
    }

    /// Takes how wide the page draws each camera, `(stream, width)`, in
    /// place of what it said before: the cameras it draws share its
    /// pictures from now on, and one it no longer draws waits no more.
    pub fn set_widths(&mut self, widths: impl IntoIterator<Item = (u16, u32)>) {
        self.widths = widths.into_iter().collect();
        let shown = self
            .cameras
            .iter()
            .filter(|stream| self.shows(**stream))
            .count();
        self.interval = self.share.interval(shown);
        let widths = &self.widths;
        self.newest
            .retain(|stream, _| widths.get(stream).is_none_or(|width| *width > 0));
    }

    /// Whether the page draws camera `stream`: unless it said it doesn't.
    #[must_use]
    pub fn shows(&self, stream: u16) -> bool {
        self.widths.get(&stream).is_none_or(|width| *width > 0)
    }

    /// How wide the page draws camera `stream`, if it has said.
    #[must_use]
    pub fn width(&self, stream: u16) -> Option<u32> {
        self.widths.get(&stream).copied()
    }

    /// The time between two pictures of one camera the page shows.
    #[must_use]
    pub fn interval(&self) -> Duration {
        self.interval
    }

    /// From when camera `stream` may have its next picture taken: at once
    /// if none was yet.
    fn due_from(&self, stream: u16) -> Option<Instant> {
        self.due.get(&stream).copied()
    }

    /// Whether camera `stream` may have its next picture taken at `now`.
    /// A picture a little early counts as due: capture offers frames as
    /// often as the share and no more, each up to an eighth of an interval
    /// early, and a page that waited for each would miss one now and then.
    fn due(&self, stream: u16, now: Instant) -> bool {
        self.due_from(stream)
            .is_none_or(|due| now + self.interval / 8 >= due)
    }

    /// Whether camera `stream`'s share would take a picture offered now
    /// by `by`, when its next frame is expected: if not, a picture made of
    /// this frame would only be replaced by the next. Never for a camera
    /// the page doesn't draw.
    #[must_use]
    pub fn wants(&self, stream: u16, by: Instant) -> bool {
        self.shows(stream) && self.due(stream, by)
    }

    /// Keeps `picture` as camera `stream`'s newest at `now`, in place of any
    /// waiting, if the page draws that camera.
    pub fn offer(&mut self, stream: u16, picture: Bytes, now: Instant) -> Offered {
        if !self.shows(stream) {
            return Offered::Unshown;
        }
        let due_from = self.due_from(stream);
        let offered = match self.newest.insert(stream, (picture, now)) {
            None => Offered::Waits,
            Some((_, offered)) => {
                // Due once offered and its camera's share allowed one.
                let due = due_from.map_or(offered, |due| due.max(offered));
                if now.saturating_duration_since(due) > SLOW {
                    Offered::Dropped
                } else {
                    Offered::Thinned
                }
            }
        };
        let counts = self.counts.entry(stream).or_default();
        match offered {
            Offered::Thinned => counts.thinned += 1,
            Offered::Dropped => counts.dropped += 1,
            Offered::Waits | Offered::Unshown => {}
        }
        offered
    }

    /// The pictures whose camera's share allows one at `now`, taken.
    pub fn take_due(&mut self, now: Instant) -> Vec<Bytes> {
        let due: Vec<u16> = self
            .newest
            .keys()
            .copied()
            .filter(|stream| self.due(*stream, now))
            .collect();
        due.into_iter()
            .filter_map(|stream| {
                // The next is due an interval after this one was, so the
                // share holds over time however late the page looks; after
                // a pause, an interval from now.
                let next = match self.due.get(&stream) {
                    Some(due) if now <= *due + self.interval => *due + self.interval,
                    _ => now + self.interval,
                };
                self.due.insert(stream, next);
                self.counts.entry(stream).or_default().sent += 1;
                self.newest.remove(&stream).map(|(picture, _)| picture)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cameras 1 and 2 on a page, each a picture every 100 ms.
    fn waiting() -> Waiting {
        let share = PageShare {
            pictures_per_second: 20,
            camera_max_fps: 10,
        };
        Waiting::new(share, vec![1, 2])
    }

    #[test]
    fn a_pages_pictures_are_shared_evenly_among_its_cameras_within_each_cap() {
        let share = PageShare::default();
        let fps = |cameras| 1.0 / share.interval(cameras).as_secs_f64();
        assert!((fps(1) - 30.0).abs() < 0.01, "one camera keeps its own cap");
        assert!((fps(2) - 30.0).abs() < 0.01);
        assert!((fps(5) - 12.0).abs() < 0.01);
        assert!((fps(0) - 30.0).abs() < 0.01);
        // Never none: a page with more cameras than pictures still sees each.
        assert!((fps(100) - 1.0).abs() < 0.01);
    }

    #[test]
    fn only_each_cameras_newest_waits_for_its_share_and_is_sent_when_due() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut waiting = waiting();
        let picture = |n: u8| Bytes::from(vec![n]);

        // The first picture of a camera goes at once.
        assert_eq!(waiting.offer(1, picture(1), at(0)), Offered::Waits);
        assert_eq!(waiting.take_due(at(0)), [picture(1)]);
        // Within its interval, newer pictures replace each other: thinned.
        assert_eq!(waiting.offer(1, picture(2), at(30)), Offered::Waits);
        assert_eq!(waiting.offer(1, picture(3), at(60)), Offered::Thinned);
        assert_eq!(waiting.take_due(at(80)), Vec::<Bytes>::new());
        // Once due, the newest goes, even if no newer one comes: a camera
        // that stops still shows its last picture.
        assert_eq!(waiting.take_due(at(100)), [picture(3)]);
        assert_eq!(waiting.take_due(at(500)), Vec::<Bytes>::new());

        // Another camera has its own share.
        assert_eq!(waiting.offer(2, picture(20), at(110)), Offered::Waits);
        assert_eq!(waiting.take_due(at(110)), [picture(20)]);

        // A picture due and not yet taken is thinned if the next comes
        // before a page would have looked, and dropped if after: the page
        // is slow.
        assert_eq!(waiting.offer(1, picture(4), at(250)), Offered::Waits);
        assert_eq!(waiting.offer(1, picture(5), at(260)), Offered::Thinned);
        assert_eq!(waiting.offer(1, picture(6), at(400)), Offered::Dropped);
        assert_eq!(waiting.take_due(at(410)), [picture(6)]);

        // Each camera's are counted for the page.
        let counts = |sent, thinned, dropped| PageCounts {
            sent,
            thinned,
            dropped,
        };
        assert_eq!(waiting.counts()[&1], counts(3, 2, 1));
        assert_eq!(waiting.counts()[&2], counts(1, 0, 0));
    }

    #[test]
    fn a_camera_offered_at_its_share_with_jitter_is_sent_every_picture() {
        let start = Instant::now();
        let mut waiting = waiting();
        let mut sent = 0;
        // Ten a second, each up to 12 ms early or late, as capture offers
        // them at the share's rate, the page looking 0 to 30 ms later.
        for picture in 0..100_u64 {
            let jitter = [0, 12, 5, 0, 7][usize::try_from(picture % 5).unwrap_or(0)];
            let offered = start + Duration::from_millis(picture * 100 + jitter);
            assert_ne!(
                waiting.offer(1, Bytes::from_static(b"p"), offered),
                Offered::Thinned,
                "picture {picture}"
            );
            let looked = offered + Duration::from_millis((picture * 7) % 31);
            sent += waiting.take_due(looked).len();
        }
        assert!(sent >= 99, "{sent} sent");
    }

    #[test]
    fn a_camera_is_wanted_only_if_its_share_takes_a_picture_before_its_next_frame() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut waiting = waiting();
        // Never sent: wanted at once.
        assert!(waiting.wants(1, at(0)));
        waiting.offer(1, Bytes::from_static(b"a"), at(0));
        waiting.take_due(at(0));
        // Next due at 100 ms: a frame at 50 ms whose next comes at 80 ms
        // isn't, one whose next comes at 110 ms is.
        assert!(!waiting.wants(1, at(80)));
        assert!(waiting.wants(1, at(110)));
        // Another camera has its own share.
        assert!(waiting.wants(2, at(10)));
    }

    #[test]
    fn only_the_cameras_a_page_draws_share_its_pictures_and_are_sent() {
        let start = Instant::now();
        let share = PageShare {
            pictures_per_second: 30,
            camera_max_fps: 30,
        };
        let mut waiting = Waiting::new(share, vec![1, 2, 3]);
        // Until it says, every camera is drawn: 10 a second each.
        assert_eq!(waiting.interval(), Duration::from_secs(1) / 10);
        waiting.offer(3, Bytes::from_static(b"3"), start);
        // It draws two: 15 each; the third waits no more and isn't wanted.
        waiting.set_widths([(1, 640), (2, 384), (3, 0)]);
        assert_eq!(waiting.interval(), Duration::from_secs(1) / 15);
        assert!(!waiting.shows(3));
        assert!(!waiting.wants(3, start));
        assert_eq!(
            waiting.offer(3, Bytes::from_static(b"3"), start),
            Offered::Unshown
        );
        assert_eq!(waiting.take_due(start), Vec::<Bytes>::new());
        // Only one: the camera's own cap.
        waiting.set_widths([(1, 640), (2, 0), (3, 0)]);
        assert_eq!(waiting.interval(), Duration::from_secs(1) / 30);
        // A camera it doesn't name is taken as drawn.
        waiting.set_widths([(1, 640)]);
        assert!(waiting.shows(3));
        assert_eq!(waiting.interval(), Duration::from_secs(1) / 10);
    }
}
