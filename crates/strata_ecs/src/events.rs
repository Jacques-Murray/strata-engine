//! Event buffers: the ECS event bus.

use crate::world::World;

/// A buffer of events of type `T`, stored as a resource and registered with
/// [`World::add_event`].
///
/// Readers pick the window they need:
///
/// - [`Events::this_tick`]: events sent since the current fixed tick began. Use it from
///   `FixedUpdate` systems. What they see depends only on the simulation, never on how ticks
///   are grouped into frames, so determinism holds at any frame rate (SRS §2.5).
/// - [`Events::this_frame`]: every event sent during the current frame, across all of its
///   fixed ticks. Use it from `Update`, `Render` and `Last` systems (e.g. to play a sound for
///   each collision), so events from a frame that ran several ticks are not missed.
///
/// The runner calls [`World::begin_event_tick`] before each fixed tick and
/// [`World::end_event_frame`] at the end of each frame. Storage is reused, so steady-state
/// sending does not allocate (NFR-5.3).
#[derive(Debug)]
pub struct Events<T> {
    events: Vec<T>,
    tick_start: usize,
}

impl<T> Default for Events<T> {
    fn default() -> Self {
        Self {
            events: Vec::new(),
            tick_start: 0,
        }
    }
}

impl<T> Events<T> {
    /// Creates an empty buffer.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sends an event.
    pub fn send(&mut self, event: T) {
        self.events.push(event);
    }

    /// Events sent since the current (or most recent) fixed tick began.
    pub fn this_tick(&self) -> impl ExactSizeIterator<Item = &T> + '_ {
        self.events[self.tick_start..].iter()
    }

    /// Events sent since the current frame began.
    pub fn this_frame(&self) -> impl ExactSizeIterator<Item = &T> + '_ {
        self.events.iter()
    }

    /// Number of events sent this frame.
    #[must_use]
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// Whether no events were sent this frame.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// Starts a new fixed tick: [`Events::this_tick`] becomes empty.
    pub fn begin_tick(&mut self) {
        self.tick_start = self.events.len();
    }

    /// Ends the frame: drops every event, keeping the capacity.
    pub fn end_frame(&mut self) {
        self.events.clear();
        self.tick_start = 0;
    }
}

/// Which boundary a registered event buffer is being advanced past.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EventBoundary {
    Tick,
    Frame,
}

pub(crate) fn advance<T: 'static>(world: &mut World, boundary: EventBoundary) {
    if let Some(events) = world.resource_mut::<Events<T>>() {
        match boundary {
            EventBoundary::Tick => events.begin_tick(),
            EventBoundary::Frame => events.end_frame(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_and_frame_windows() {
        let mut events = Events::new();
        events.begin_tick();
        events.send(1);
        events.send(2);
        assert_eq!(events.this_tick().copied().collect::<Vec<_>>(), [1, 2]);
        events.begin_tick();
        events.send(3);
        assert_eq!(events.this_tick().copied().collect::<Vec<_>>(), [3]);
        assert_eq!(events.this_frame().copied().collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(events.len(), 3);
        events.end_frame();
        assert!(events.is_empty());
        assert_eq!(events.this_tick().len(), 0);
    }

    #[test]
    fn world_advances_registered_events() {
        let mut world = World::new();
        world.add_event::<u32>();
        world.add_event::<u32>(); // Registering twice is harmless.
        world.resource_mut::<Events<u32>>().unwrap().send(7);
        world.begin_event_tick();
        assert_eq!(
            world.resource::<Events<u32>>().unwrap().this_tick().len(),
            0
        );
        assert_eq!(world.resource::<Events<u32>>().unwrap().len(), 1);
        world.end_event_frame();
        assert!(world.resource::<Events<u32>>().unwrap().is_empty());
    }
}
