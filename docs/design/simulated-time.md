# A simulation's time read from its clock, beside the two timestamps

## Context

A robot recorded from a simulation runs on the simulation's time, not the
machine's. The simulation can pause, be stepped one tick at a time, run
slower than real time when its scene is heavy, or several times faster
when nothing watches it, and a reset can take its time back to zero.
Recorded only by when Kapto received each message, such an episode looks
wrong: a pause shows as a silence, a simulation at half speed shows every
stream at half its declared rate, so pre-flight and the rate checks call
it slow, and a replay plays at the machine's pace rather than the
simulation's.

Simulators say what their time is in more than one way:

- **On ROS 2's `/clock`**, a `rosgraph_msgs/msg/Clock`, which nodes follow
  with `use_sim_time`: Isaac Sim, Gazebo through its bridge, MuJoCo
  through its ros2_control integration, CARLA's bridge and others. This
  is the common case.
- **On a topic of the simulation's own**, as a plain number of seconds,
  where a simulator doesn't publish `/clock` unless a script does.
- **As a field of its own messages**, for a simulation that sends over
  UDP or TCP without ROS: a learning environment, a physics engine driven
  from a script.

Their time can go back: Gazebo's and MuJoCo's resets take it to zero,
and so does Isaac Sim's when asked to; by default Isaac Sim keeps
counting across them.

What has to hold:

- **Two timestamps per message, never mixed or overwritten**: the receive
  time and the source's time as received. A simulation's time is neither.
  Over ROS 2, the source time is the publisher's timestamp, which the
  middleware sets from the publishing machine's clock even for a node on
  simulated time; the simulated time is in the message's header stamp,
  stored with the payload as received.
- **Nothing on the capture path per message.** Capture can't decode every
  message for its time.
- **A recording carries everything it was recorded with**, and what is
  computed after it is finalised lives beside it.
- **A real robot's recording doesn't change.**

## Approach

**The package says which value is the simulation's time, as a role.**
`mapping.toml` gives the role `time.simulated` to one decoded field of one
stream, as it gives `gripper.opening` to one:

```toml
[roles]
"time.simulated" = "clock.time"
```

The field is of a type the decoders gain for this, `time`: a ROS
`builtin_interfaces/msg/Time` (seconds and nanoseconds) read as one value,
or a number read as seconds, or as nanoseconds with `unit = "ns"`. So the
role points at `/clock`'s `clock`, at a topic of the simulation's own, or
at a field of a UDP or TCP message alike. Without the role, nothing below
happens.

**The stream is recorded like any other.** Its messages are stored as
received, with their two timestamps; nothing else in the recording
changes, and nothing is added to the MCAP: the clock stream's own channel
is the record of the simulation's time.

**Simulated time is a mapping from receive time, worked out from the
clock's messages.** Each message pairs the time Kapto received it with
the simulated time it carries; between two messages, simulated time is
taken to move as it did between them. Where it doesn't move, the
simulation was paused or waiting to be stepped; so it was too where its
clock fell silent for many times longer than it usually waits between
messages and came back no more than a tick on, as a simulation that
publishes its clock only while it plays does when paused. Where it goes
back by more than a tick, the largest step forward it has taken since its
last reset, the simulation was reset: the mapping starts a
new segment there, rather than calling the clock broken; a smaller step
back is a message out of order, left out. The mapping is worked
out once, by the worker once the episode is finalised, and kept as a few
points per segment that stay within 10 ms of the clock's readings; a
replay maps time by those points, so it plays in simulated time once the
worker has run.
Live, the page follows the newest clock values the viewer's bridge sends
and judges a pause by the same rule, with the package's `pause_silence`,
which the API gives with the robot: against the median of the clock's last
32 waits between moves, and never sooner than a quarter of a second, so a
clock that moves every few milliseconds doesn't flicker into a pause.

**The episode's runtime state says how the simulation ran**, worked out
by the worker once the episode is finalised, from the values its quality
checks read of the recording, kept in `kapto.db` and given by the API
with the episode: its simulated start, end and duration, the ratio of
simulated to real time while it ran, each pause and each reset with when
it happened. `episode.json` doesn't change: it is hashed in the manifest
before `_FINALISED`, and nothing may change it after. An uploaded episode
doesn't carry it, but its recording holds every clock message, so it can
be worked out again from the recording alone.

**Rates are judged in simulated time.** With the role given, pre-flight's
rate check, the rate checks and the loss estimated from silences count a
stream's messages per simulated second against its `rate_hz`, and a
silence while the simulation is paused is no loss: a simulated sensor
publishes per simulated tick, whatever the simulation's speed. Kapto
keeping up with the real rate messages arrive at is still checked as
for any robot.

Capture reads simulated time without decoding anything more than it does:
the live view already decodes the clock's field, and hands its newest
value to capture through one atomic number. The loss accounting notes it
with each batch of a stream it follows, one load of that number and never
a lock, so a silence is measured by the simulated time that passed
between the batches either side of it; pre-flight reads it at its
window's start and end. A silence's missing messages are its periods
scaled by the simulated time that passed over the real time it lasted, so
a paused simulation's are none, and across a reset, where simulated time
went back, they count in real time. As the simulation's time is read as
the live view last decoded it, as much simulated time as that may lag (at
least 48 ms) is never counted missing. Pre-flight counts each stream's
messages per simulated second of its window, or per real second if no
simulated time passed in it, the simulation paused throughout. Without the live view
nothing decodes the clock, and both count in real time as for any robot.

**Replay can play at the simulation's pace.** A replay of an episode with
a simulated clock has a *Simulated time* switch: the cursor moves through
simulated time, a pause passes as a still moment rather than a wait, the
segments between resets play one after the other with each reset marked,
and the time axis reads simulated seconds. Off, replay is as for any
episode.

**The live view shows the simulation's time** beside the receive time,
from the newest clock message, and says when it is paused.

## Consequences

- An episode from a slowed, stepped, paused, sped-up or reset simulation
  is counted and checked as it ran, and can be replayed as it ran, from
  Isaac Sim, Gazebo, MuJoCo, CARLA or a simulation sending over UDP alike.
- Everything recorded stays as received; the mapping can always be worked
  out again from the recording, and a better one later changes nothing
  stored.
- The decoders gain the `time` field type, with its own tests, round trip
  and fuzzing like the others.
- The checks that judge rates take the episode's mapping, and pick the
  clock a package says; the replay player has a second pace.
- Messages a ROS 2 tool plays back from an exported bag keep their timing
  as now; nodes on simulated time follow the `/clock` stream it holds.

## Alternatives considered

- **The simulation's time as each message's source time.** It would mean
  overwriting the timestamp the publisher gave, which is never done, and
  it loses the publisher's own clock. The header stamp already carries the
  simulated time where a message has one.
- **Each message's header stamp as its simulated time.** Reading it means
  decoding every message on the capture path, and not every message has a
  header: `/clock` itself doesn't, nor a UDP robot's. Comparing header
  stamps with the clock can be a check of its own later.
- **Simulated time as the MCAP's log time.** Every tool takes log time as
  when a message was logged, in order; a pause would put many messages at
  one moment, a reset would send time back, and a real robot recorded
  beside the simulation would fall out of order.
- **A stream key naming the clock stream, read only as
  `rosgraph_msgs/msg/Clock`.** Simpler, but it leaves out the simulators
  that don't publish `/clock` and those without ROS.
- **The mapping written into the recording when it is finalised.** It
  repeats what the clock's channel holds, and the recording is closed by
  then.
- **How the simulation ran in `episode.json`.** Written as the episode
  closes, it would mean reading the whole recording back on capture's
  side, every camera frame decompressed for a clock's messages, before
  the episode is finalised; written after, it would change a file the
  manifest vouches for.
