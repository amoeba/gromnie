//! The queue that takes events from a [`Client`](super::Client) to whatever reads them.
//!
//! It has no limit. The client can't wait while it handles a message, so a full queue
//! would have to drop events, and servers send thousands of messages in a burst. A
//! reader that has stopped shows up as a warning about the queue's length instead.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::mpsc;
use tracing::warn;

use gromnie_events::ClientEvent;

/// Far more than a burst from the server, so only a reader that's stuck or much too
/// slow gets here.
const FIRST_WARNING: usize = 10_000;

/// Make a queue for a client's events.
pub fn event_queue() -> (EventSender, EventReceiver) {
    let (tx, rx) = mpsc::unbounded_channel();
    let length = Arc::new(Length::default());
    (
        EventSender {
            tx,
            length: Arc::clone(&length),
            held: Arc::default(),
        },
        EventReceiver { rx, length },
    )
}

#[derive(Debug, Clone)]
pub struct EventSender {
    tx: mpsc::UnboundedSender<ClientEvent>,
    length: Arc<Length>,
    /// The events that wait for `release`, if `hold` was called
    held: Arc<Mutex<Option<Vec<ClientEvent>>>>,
}

impl EventSender {
    /// Queue an event. It's only lost if the receiver is gone.
    pub fn send(&self, event: ClientEvent) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        match &mut *held {
            Some(held) => held.push(event),
            None => self.queue(event),
        }
    }

    /// Keep back events from all clones of this sender until `release`.
    pub(crate) fn hold(&self) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.get_or_insert_default();
    }

    /// Queue the events that were kept back, in order.
    pub(crate) fn release(&self) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        for event in held.take().into_iter().flatten() {
            self.queue(event);
        }
    }

    fn queue(&self, event: ClientEvent) {
        // Count it first, so that the receiver can't take it before it's counted.
        let warning = self.length.add();
        if self.tx.send(event).is_err() {
            self.length.remove();
        } else if let Some(length) = warning {
            warn!(target: "events", "{length} events are waiting to be read. Is something stuck?");
        }
    }
}

#[derive(Debug)]
pub struct EventReceiver {
    rx: mpsc::UnboundedReceiver<ClientEvent>,
    length: Arc<Length>,
}

impl EventReceiver {
    /// The next event, or `None` once every sender is gone and the queue is empty.
    pub async fn recv(&mut self) -> Option<ClientEvent> {
        let event = self.rx.recv().await?;
        self.length.remove();
        Some(event)
    }

    /// Tells how many events are waiting, even after the receiver has moved elsewhere.
    pub(crate) fn waiting(&self) -> impl Fn() -> usize + Send + use<> {
        let length = Arc::clone(&self.length);
        move || length.events.load(Ordering::Relaxed)
    }

    /// The next event if there's one waiting.
    pub fn try_recv(&mut self) -> Result<ClientEvent, mpsc::error::TryRecvError> {
        let event = self.rx.try_recv()?;
        self.length.remove();
        Ok(event)
    }
}

/// Counts what's in the queue. Tokio only tells the receiver, which can't warn anyone
/// if it's stuck.
#[derive(Debug)]
struct Length {
    events: AtomicUsize,
    next_warning: AtomicUsize,
}

impl Default for Length {
    fn default() -> Self {
        Self {
            events: AtomicUsize::new(0),
            next_warning: AtomicUsize::new(FIRST_WARNING),
        }
    }
}

impl Length {
    /// Returns the length when it's time for a warning: at [`FIRST_WARNING`], then each
    /// time it doubles, until the queue has been emptied.
    fn add(&self) -> Option<usize> {
        let length = self.events.fetch_add(1, Ordering::Relaxed) + 1;
        let due = self.next_warning.load(Ordering::Relaxed);
        (length >= due
            && self
                .next_warning
                .compare_exchange(due, length * 2, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok())
        .then_some(length)
    }

    fn remove(&self) {
        if self.events.fetch_sub(1, Ordering::Relaxed) == 1 {
            self.next_warning.store(FIRST_WARNING, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gromnie_events::ClientStateEvent;

    fn event() -> ClientEvent {
        ClientEvent::State(ClientStateEvent::InWorld)
    }

    #[tokio::test]
    async fn keeps_every_event_until_its_read() {
        let (tx, mut rx) = event_queue();
        for _ in 0..FIRST_WARNING * 2 {
            tx.send(event());
        }
        drop(tx);
        let mut received = 0;
        while rx.recv().await.is_some() {
            received += 1;
        }
        assert_eq!(received, FIRST_WARNING * 2);
        assert_eq!(rx.length.events.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn warns_each_time_the_length_doubles() {
        let length = Length::default();
        let warnings: Vec<_> = (0..FIRST_WARNING * 5)
            .filter_map(|_| length.add())
            .collect();
        assert_eq!(
            warnings,
            [FIRST_WARNING, FIRST_WARNING * 2, FIRST_WARNING * 4]
        );
    }

    #[test]
    fn warns_once_while_the_length_hovers() {
        let length = Length::default();
        let mut warnings = (0..FIRST_WARNING).filter_map(|_| length.add()).count();
        for _ in 0..10 {
            length.remove();
            warnings += length.add().iter().count();
        }
        assert_eq!(warnings, 1);
    }

    #[test]
    fn warns_again_after_the_queue_was_emptied() {
        let length = Length::default();
        for _ in 0..2 {
            let warnings = (0..FIRST_WARNING).filter_map(|_| length.add()).count();
            assert_eq!(warnings, 1);
            (0..FIRST_WARNING).for_each(|_| length.remove());
        }
    }

    #[test]
    fn held_events_arrive_in_order_once_released() {
        let (tx, mut rx) = event_queue();
        let states = [
            ClientStateEvent::Connecting,
            ClientStateEvent::Connected,
            ClientStateEvent::InWorld,
        ];
        tx.hold();
        for state in &states[..2] {
            tx.clone().send(ClientEvent::State(state.clone()));
        }
        assert!(rx.try_recv().is_err());
        tx.release();
        tx.send(ClientEvent::State(states[2].clone()));
        for state in states {
            let received = rx.try_recv().unwrap();
            assert_eq!(
                format!("{received:?}"),
                format!("{:?}", ClientEvent::State(state))
            );
        }
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_closed_queue_stays_empty() {
        let (tx, rx) = event_queue();
        drop(rx);
        tx.send(event());
        assert_eq!(tx.length.events.load(Ordering::Relaxed), 0);
    }
}
