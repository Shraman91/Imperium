//! Bounded deterministic min-heap event scheduler.

use crate::{EngineError, EventKey, EventKind, EventPriority, ScheduledEvent};
use imperium_core::{EventId, SimTime};
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// Priority queue ordering events strictly by `(SimTime, EventPriority, EventId)`.
#[derive(Debug, Clone)]
pub struct Scheduler {
    queue: BinaryHeap<Reverse<ScheduledEvent>>,
    next_event_id: u64,
    max_queue_depth: usize,
}

impl Scheduler {
    /// Create an empty scheduler capped at `max_queue_depth` pending events.
    pub fn new(max_queue_depth: usize) -> Self {
        Self {
            queue: BinaryHeap::new(),
            next_event_id: 0,
            max_queue_depth,
        }
    }

    /// Number of pending scheduled events.
    pub fn len(&self) -> usize {
        self.queue.len()
    }

    /// True if no events are currently scheduled.
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// Peek at the earliest scheduled virtual timestamp.
    pub fn peek_next_time(&self) -> Option<SimTime> {
        self.queue.peek().map(|Reverse(ev)| ev.key.time)
    }

    /// Return the next event ID counter value for snapshot persistence.
    pub const fn next_event_id(&self) -> u64 {
        self.next_event_id
    }

    /// Schedule an event at `time` and `priority`.
    pub fn schedule(
        &mut self,
        time: SimTime,
        priority: EventPriority,
        kind: EventKind,
    ) -> Result<EventId, EngineError> {
        if self.queue.len() >= self.max_queue_depth {
            return Err(EngineError::EventQueueFull {
                max: self.max_queue_depth,
            });
        }
        let id = EventId(self.next_event_id);
        self.next_event_id = self
            .next_event_id
            .checked_add(1)
            .ok_or(EngineError::IdExhausted("event_id"))?;
        self.queue.push(Reverse(ScheduledEvent {
            key: EventKey { time, priority, id },
            kind,
        }));
        Ok(id)
    }

    /// Pop the lowest-key scheduled event.
    pub fn pop_next(&mut self) -> Option<ScheduledEvent> {
        self.queue.pop().map(|Reverse(ev)| ev)
    }

    /// Export all pending events in strictly sorted execution order for deterministic snapshots.
    pub fn sorted_events(&self) -> Vec<ScheduledEvent> {
        let mut events: Vec<ScheduledEvent> =
            self.queue.iter().map(|Reverse(ev)| ev.clone()).collect();
        events.sort();
        events
    }

    /// Rebuild a scheduler from snapshot state.
    pub fn from_snapshot(
        max_queue_depth: usize,
        next_event_id: u64,
        events: Vec<ScheduledEvent>,
    ) -> Result<Self, EngineError> {
        if events.len() > max_queue_depth {
            return Err(EngineError::EventQueueFull {
                max: max_queue_depth,
            });
        }
        let mut queue = BinaryHeap::with_capacity(events.len());
        for ev in events {
            queue.push(Reverse(ev));
        }
        Ok(Self {
            queue,
            next_event_id,
            max_queue_depth,
        })
    }
}
