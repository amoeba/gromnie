//! Passes a client's events to its consumer.

use tokio::sync::mpsc;

use crate::event_consumer::EventConsumer;
use gromnie_client::client::EventReceiver;
use gromnie_events::{
    ClientEvent, ClientSystemEvent, EventContext, EventEnvelope, EventSource, EventType,
    SystemEvent,
};

/// Give the consumer each event until the client is gone.
///
/// `requests` are system events that don't come from the client, such as a request to
/// reload scripts.
pub(crate) async fn read_events(
    client_id: u32,
    mut events: EventReceiver,
    mut requests: mpsc::UnboundedReceiver<SystemEvent>,
    mut consumer: Box<dyn EventConsumer>,
) {
    let mut sequence = 0;
    loop {
        let (event, source) = tokio::select! {
            event = events.recv() => match event {
                Some(event) => from_client(client_id, event),
                None => return,
            },
            Some(request) = requests.recv() => (EventType::System(request), EventSource::System),
        };
        let context = EventContext::new(client_id, sequence);
        consumer.handle_event(EventEnvelope::new(event, context, source));
        sequence += 1;
    }
}

fn from_client(client_id: u32, event: ClientEvent) -> (EventType, EventSource) {
    match event {
        ClientEvent::Protocol(event) => (EventType::Protocol(event), EventSource::Network),
        ClientEvent::State(event) => (EventType::State(event), EventSource::ClientInternal),
        ClientEvent::System(event) => (
            EventType::System(system_event(client_id, event)),
            EventSource::System,
        ),
    }
}

fn system_event(client_id: u32, event: ClientSystemEvent) -> SystemEvent {
    match event {
        ClientSystemEvent::AuthenticationSucceeded => {
            SystemEvent::AuthenticationSucceeded { client_id }
        }
        ClientSystemEvent::AuthenticationFailed { reason } => {
            SystemEvent::AuthenticationFailed { client_id, reason }
        }
        ClientSystemEvent::ConnectingStarted => SystemEvent::ConnectingStarted { client_id },
        ClientSystemEvent::ConnectingProgress { progress } => SystemEvent::ConnectingProgress {
            client_id,
            progress,
        },
        ClientSystemEvent::ConnectingDone => SystemEvent::ConnectingDone { client_id },
        ClientSystemEvent::UpdatingStarted => SystemEvent::UpdatingStarted { client_id },
        ClientSystemEvent::UpdatingProgress { progress } => SystemEvent::UpdatingProgress {
            client_id,
            progress,
        },
        ClientSystemEvent::UpdatingDone => SystemEvent::UpdatingDone { client_id },
        ClientSystemEvent::LoginSucceeded {
            character_id,
            character_name,
        } => SystemEvent::LoginSucceeded {
            character_id,
            character_name,
        },
        ClientSystemEvent::Disconnected {
            will_reconnect,
            reconnect_attempt,
            delay_secs,
        } => SystemEvent::Disconnected {
            client_id,
            will_reconnect,
            reconnect_attempt,
            delay_secs,
        },
        ClientSystemEvent::Reconnecting {
            attempt,
            delay_secs,
        } => SystemEvent::Reconnecting {
            client_id,
            attempt,
            delay_secs,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gromnie_client::client::event_queue;
    use gromnie_events::ClientStateEvent;

    struct Collect(mpsc::UnboundedSender<EventEnvelope>);

    impl EventConsumer for Collect {
        fn handle_event(&mut self, envelope: EventEnvelope) {
            let _ = self.0.send(envelope);
        }
    }

    #[tokio::test]
    async fn requests_arrive_with_the_clients_events_until_it_is_gone() {
        let (event_tx, events) = event_queue();
        let (request_tx, requests) = mpsc::unbounded_channel();
        let (seen_tx, mut seen) = mpsc::unbounded_channel();
        let reader = tokio::spawn(read_events(7, events, requests, Box::new(Collect(seen_tx))));

        event_tx.send(ClientEvent::State(ClientStateEvent::InWorld));
        let first = seen.recv().await.unwrap();
        assert!(matches!(
            first.event,
            EventType::State(ClientStateEvent::InWorld)
        ));
        assert_eq!(first.context.client_id, 7);

        request_tx
            .send(SystemEvent::ReloadScripts {
                script_dir: "scripts".into(),
            })
            .unwrap();
        let second = seen.recv().await.unwrap();
        assert!(matches!(
            second.event,
            EventType::System(SystemEvent::ReloadScripts { .. })
        ));

        // A signal handler keeps its sender forever, so that mustn't keep this going
        drop(event_tx);
        reader.await.unwrap();
        drop(request_tx);
    }
}
