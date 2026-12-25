use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{RwLock, broadcast, mpsc, watch};
use tracing::{error, info};

use crate::event_bus::{EventBus, EventEnvelope};
use crate::event_consumer::EventConsumer;
use crate::event_wrapper::EventWrapper;
use gromnie_client::client::{Client, EventSender, event_queue};
use gromnie_client::transport::ClientTransport;

// Re-export ClientConfig from gromnie-client
pub use gromnie_client::config::ClientConfig;

pub type TransportFactory = Arc<dyn Fn(&ClientConfig) -> Box<dyn ClientTransport> + Send + Sync>;

pub(crate) async fn create_client_from_config(
    config: &ClientConfig,
    raw_event_tx: EventSender,
    transport_factory: Option<&TransportFactory>,
) -> (
    Client,
    mpsc::UnboundedSender<gromnie_events::SimpleClientAction>,
) {
    if let Some(factory) = transport_factory {
        Client::new_with_transport(
            config.id,
            config.address.clone(),
            config.account_name.clone(),
            config.password.clone(),
            config.character_name.clone(),
            raw_event_tx,
            config.reconnect,
            factory(config),
        )
        .await
    } else {
        Client::new_with_reconnect(
            config.id,
            config.address.clone(),
            config.account_name.clone(),
            config.password.clone(),
            config.character_name.clone(),
            raw_event_tx,
            config.reconnect,
        )
        .await
    }
}

/// Configuration for running clients - either single or multi-client
#[derive(Clone, Debug)]
pub enum RunConfig {
    /// Run a single client
    Single {
        /// Client configuration
        client: ClientConfig,
    },
    /// Run multiple clients
    Multi {
        /// Base server address (e.g., "localhost:9000")
        server_address: String,
        /// Number of clients to spawn
        num_clients: u32,
        /// Delay between spawning each client (milliseconds)
        spawn_interval_ms: u64,
        /// If true, all clients share a single event bus
        shared_event_bus: bool,
    },
}

impl RunConfig {
    /// Create a single-client run config
    pub fn single(client: ClientConfig) -> Self {
        Self::Single { client }
    }

    /// Create a multi-client run config
    pub fn multi(
        server_address: String,
        num_clients: u32,
        spawn_interval_ms: u64,
        shared_event_bus: bool,
    ) -> Self {
        Self::Multi {
            server_address,
            num_clients,
            spawn_interval_ms,
            shared_event_bus,
        }
    }

    /// Create a multi-client run config with defaults
    pub fn multi_default(server_address: String, num_clients: u32) -> Self {
        Self::Multi {
            server_address,
            num_clients,
            spawn_interval_ms: 1000,
            shared_event_bus: false,
        }
    }
}

/// Configuration for running multiple clients
#[derive(Clone, Debug)]
pub struct MultiClientConfig {
    /// Base server address (e.g., "localhost:9000")
    pub server_address: String,

    /// Number of clients to spawn
    pub num_clients: u32,

    /// Delay between spawning each client (milliseconds)
    pub spawn_interval_ms: u64,

    /// If true, all clients share a single event bus
    /// If false, each client gets its own event bus
    pub shared_event_bus: bool,
}

impl MultiClientConfig {
    /// Create a new multi-client config with defaults
    pub fn new(server_address: String, num_clients: u32) -> Self {
        Self {
            server_address,
            num_clients,
            spawn_interval_ms: 1000,
            shared_event_bus: false,
        }
    }

    /// Set the spawn interval
    pub fn with_spawn_interval(mut self, interval_ms: u64) -> Self {
        self.spawn_interval_ms = interval_ms;
        self
    }

    /// Set whether to use a shared event bus
    pub fn with_shared_event_bus(mut self, shared: bool) -> Self {
        self.shared_event_bus = shared;
        self
    }
}

/// Statistics shared across all clients in a multi-client run
#[derive(Default)]
pub struct MultiClientStats {
    /// Number of clients we attempted to spawn
    pub attempted: AtomicU32,
    /// Number of clients that successfully started
    pub spawned: AtomicU32,
    /// Number of clients that authenticated successfully
    pub authenticated: AtomicU32,
    /// Number of characters created
    pub character_created: AtomicU32,
    /// Number of clients that logged in successfully
    pub logged_in: AtomicU32,
    /// Number of errors encountered
    pub errors: AtomicU32,
    /// Number of client tasks that panicked or failed to start
    pub task_failures: AtomicU32,
}

impl MultiClientStats {
    /// Print statistics to the log
    pub fn print(&self, elapsed_secs: u64) {
        let attempted = self.attempted.load(Ordering::SeqCst);
        let spawned = self.spawned.load(Ordering::SeqCst);
        let auth = self.authenticated.load(Ordering::SeqCst);
        let login = self.logged_in.load(Ordering::SeqCst);
        let char_created = self.character_created.load(Ordering::SeqCst);
        let errors = self.errors.load(Ordering::SeqCst);
        let task_failures = self.task_failures.load(Ordering::SeqCst);

        info!(
            "[Stats @ {}s] Attempted: {} | Spawned: {} | Auth: {} | LoggedIn: {} | CharCreated: {} | Errors: {} | TaskFailures: {}",
            elapsed_secs, attempted, spawned, auth, login, char_created, errors, task_failures
        );
    }

    /// Print final statistics
    pub fn print_final(&self, total_time: Duration) {
        let attempted = self.attempted.load(Ordering::SeqCst);
        let spawned = self.spawned.load(Ordering::SeqCst);
        let auth = self.authenticated.load(Ordering::SeqCst);
        let login = self.logged_in.load(Ordering::SeqCst);
        let errors = self.errors.load(Ordering::SeqCst);
        let task_failures = self.task_failures.load(Ordering::SeqCst);

        info!("========================================");
        info!("Multi-client run complete");
        info!("Total time: {:.2}s", total_time.as_secs_f64());
        info!("========================================");
        info!("Client Launch:");
        info!("  Attempted:      {}", attempted);
        info!("  Spawned:        {}", spawned);
        info!("  Task failures:  {}", task_failures);
        info!(
            "  Failed to spawn: {}",
            attempted.saturating_sub(spawned + task_failures)
        );
        info!("========================================");
        info!("Client Progress:");
        info!("  Authenticated:  {}", auth);
        info!("  Logged in:      {}", login);
        info!("  Auth/login errors: {}", errors);
        info!("========================================");
        if attempted > 0 {
            info!(
                "Success rate: {:.1}% ({} / {} attempted)",
                (login as f64 / attempted as f64) * 100.0,
                login,
                attempted
            );
        }
        info!("========================================");
    }
}

/// Factory for creating consumers for each client in a multi-client run
///
/// This trait allows the caller to customize which consumers are created
/// for each client, while the runner handles the orchestration.
pub trait MultiClientConsumerFactory: Send + Sync {
    /// Create a consumer for a specific client
    fn create_consumer(
        &self,
        client_id: u32,
        client_config: &ClientConfig,
        action_tx: mpsc::UnboundedSender<gromnie_events::SimpleClientAction>,
    ) -> Box<dyn EventConsumer>;
}

/// Simple adapter to convert a closure into a MultiClientConsumerFactory
pub struct FnConsumerFactory<F>
where
    F: Fn(
            u32,
            &ClientConfig,
            mpsc::UnboundedSender<gromnie_events::SimpleClientAction>,
        ) -> Box<dyn EventConsumer>
        + Send
        + Sync,
{
    f: F,
}

impl<F> FnConsumerFactory<F>
where
    F: Fn(
            u32,
            &ClientConfig,
            mpsc::UnboundedSender<gromnie_events::SimpleClientAction>,
        ) -> Box<dyn EventConsumer>
        + Send
        + Sync,
{
    pub fn new(f: F) -> Self {
        Self { f }
    }
}

impl<F> MultiClientConsumerFactory for FnConsumerFactory<F>
where
    F: Fn(
            u32,
            &ClientConfig,
            mpsc::UnboundedSender<gromnie_events::SimpleClientAction>,
        ) -> Box<dyn EventConsumer>
        + Send
        + Sync,
{
    fn create_consumer(
        &self,
        client_id: u32,
        client_config: &ClientConfig,
        action_tx: mpsc::UnboundedSender<gromnie_events::SimpleClientAction>,
    ) -> Box<dyn EventConsumer> {
        (self.f)(client_id, client_config, action_tx)
    }
}

/// Shared event bus manager that owns the central event bus
#[derive(Clone)]
pub struct EventBusManager {
    pub(crate) event_bus: Arc<EventBus>,
}

impl EventBusManager {
    /// Create a new event bus manager
    pub fn new(capacity: usize) -> Self {
        let (event_bus, _) = EventBus::new(capacity);
        Self {
            event_bus: Arc::new(event_bus),
        }
    }

    /// Create an event sender for a specific client
    pub fn create_sender(&self, client_id: u32) -> crate::event_bus::EventSender {
        self.event_bus.create_sender(client_id)
    }

    /// Create a new event subscriber
    pub fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.event_bus.subscribe()
    }

    /// Get the number of subscribers
    pub fn subscriber_count(&self) -> usize {
        self.event_bus.subscriber_count()
    }
}

/// Run the client with the provided configuration and event consumer factory
///
/// This encapsulates the common client loop logic:
/// - Creates and connects the client
/// - Spawns event handler task
/// - Runs the network loop with keepalive
/// - Handles graceful shutdown
///
/// The event_consumer_factory is called with the action_tx channel after the client is created.
pub async fn run_client<C, F>(
    config: ClientConfig,
    event_bus_manager: Arc<EventBusManager>,
    event_consumer_factory: F,
    shutdown_rx: Option<tokio::sync::watch::Receiver<bool>>,
) where
    C: EventConsumer,
    F: FnOnce(mpsc::UnboundedSender<gromnie_events::SimpleClientAction>) -> C,
{
    // Create a channel for raw events from client to EventWrapper
    let (raw_event_tx, raw_event_rx) = event_queue();

    // Spawn EventWrapper to bridge client events to event bus
    let event_wrapper = EventWrapper::new(config.id, event_bus_manager.event_bus.clone());
    tokio::spawn(async move {
        event_wrapper.run(raw_event_rx).await;
    });

    // Subscribe to the event bus for the consumer
    let event_rx = event_bus_manager.subscribe();

    let (client, action_tx) = create_client_from_config(&config, raw_event_tx, None).await;

    // Wrap client in Arc<RwLock<>> for shared access
    let client = Arc::new(RwLock::new(client));

    // Create the event consumer with the action_tx
    let event_consumer = event_consumer_factory(action_tx);

    // Run the client with the event consumer
    run_client_internal(client, event_rx, Box::new(event_consumer), shutdown_rx).await;
}

/// Run the client with multiple event consumers (event bus pattern)
///
/// This allows registering multiple independent event consumers that each receive
/// all events from the client's event broadcast channel.
pub async fn run_client_with_consumers<F>(
    config: ClientConfig,
    event_bus_manager: Arc<EventBusManager>,
    consumers_factory: F,
    shutdown_rx: Option<tokio::sync::watch::Receiver<bool>>,
) where
    F: FnOnce(
        mpsc::UnboundedSender<gromnie_events::SimpleClientAction>,
    ) -> Vec<Box<dyn EventConsumer>>,
{
    use crate::event_bus::{EventEnvelope, EventSource, EventType, SystemEvent};

    // Create a channel for raw events from client to EventWrapper
    let (raw_event_tx, raw_event_rx) = event_queue();

    // Spawn EventWrapper to bridge client events to event bus
    let event_wrapper = EventWrapper::new(config.id, event_bus_manager.event_bus.clone());
    tokio::spawn(async move {
        event_wrapper.run(raw_event_rx).await;
    });

    let (client, action_tx) = create_client_from_config(&config, raw_event_tx, None).await;

    // Wrap client in Arc<RwLock<>> for shared access
    let client = Arc::new(RwLock::new(client));

    // Create all event consumers
    let mut consumers = consumers_factory(action_tx);

    // Create a shutdown sender that will be used to signal consumers to stop
    let shutdown_sender = event_bus_manager.create_sender(config.id);

    // Spawn a task for each consumer with its own event receiver
    let mut consumer_tasks = Vec::new();
    for (idx, mut consumer) in consumers.drain(..).enumerate() {
        let mut consumer_rx = event_bus_manager.subscribe();
        let handle = tokio::spawn(async move {
            info!(target: "events", "Event consumer {} started", idx);

            loop {
                match consumer_rx.recv().await {
                    Ok(envelope) => {
                        // Check if this is a shutdown event
                        if matches!(&envelope.event, EventType::System(SystemEvent::Shutdown)) {
                            info!(target: "events", "Event consumer {} received shutdown signal", idx);
                            break;
                        }
                        consumer.handle_event(envelope);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        error!(target: "events", "Consumer {} lagged, {} messages were skipped", idx, skipped);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        info!(target: "events", "Event channel closed for consumer {}", idx);
                        break;
                    }
                }
            }

            info!(target: "events", "Event consumer {} stopped", idx);
        });
        consumer_tasks.push(handle);
    }

    // Run the main client loop without event handling (consumers handle events)
    run_client_loop(client, shutdown_rx).await;

    // Send shutdown event to all consumers
    info!(target: "events", "Sending shutdown signal to consumers");
    let shutdown_event =
        EventEnvelope::system_event(SystemEvent::Shutdown, config.id, 0, EventSource::System);
    shutdown_sender.publish(shutdown_event);

    // Give consumers a moment to receive and process the shutdown event
    tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;

    // Wait for consumer tasks to finish
    info!(target: "events", "Waiting for {} consumer tasks to finish", consumer_tasks.len());
    for task in consumer_tasks {
        let _ = task.await;
    }
}

/// Run the client and also send the action_tx channel back to the caller
///
/// This variant is useful for the TUI version where the app needs the action_tx
/// to send commands to the client.
pub async fn run_client_with_action_channel<C, F>(
    config: ClientConfig,
    event_bus_manager: Arc<EventBusManager>,
    event_consumer_factory: F,
    action_tx_sender: mpsc::UnboundedSender<
        mpsc::UnboundedSender<gromnie_events::SimpleClientAction>,
    >,
    shutdown_rx: tokio::sync::watch::Receiver<bool>,
) where
    C: EventConsumer,
    F: FnOnce(mpsc::UnboundedSender<gromnie_events::SimpleClientAction>) -> C,
{
    // Create a channel for raw events from client to EventWrapper
    let (raw_event_tx, raw_event_rx) = event_queue();

    // Spawn EventWrapper to bridge client events to event bus
    let event_wrapper = EventWrapper::new(config.id, event_bus_manager.event_bus.clone());
    tokio::spawn(async move {
        event_wrapper.run(raw_event_rx).await;
    });

    // Subscribe to the event bus for the consumer
    let event_rx = event_bus_manager.subscribe();

    let (client, action_tx) = create_client_from_config(&config, raw_event_tx, None).await;

    // Wrap client in Arc<RwLock<>> for shared access
    let client = Arc::new(RwLock::new(client));

    // Send the action_tx channel back to the caller (e.g., TUI)
    let _ = action_tx_sender.send(action_tx.clone());

    // Create the event consumer with the action_tx
    let event_consumer = event_consumer_factory(action_tx);

    // Run the client with the event consumer
    run_client_internal(
        client,
        event_rx,
        Box::new(event_consumer),
        Some(shutdown_rx),
    )
    .await;
}

/// Internal client runner implementation
pub(crate) async fn run_client_internal(
    client: Arc<RwLock<Client>>,
    mut event_rx: broadcast::Receiver<EventEnvelope>,
    mut event_consumer: Box<dyn EventConsumer>,
    shutdown_rx: Option<tokio::sync::watch::Receiver<bool>>,
) {
    // Spawn event handler task
    let event_task = tokio::spawn(async move {
        info!(target: "events", "Event handler task started");

        loop {
            match event_rx.recv().await {
                Ok(envelope) => {
                    event_consumer.handle_event(envelope);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    error!(target: "events", "Event receiver lagged, {} messages were skipped", skipped);
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    info!(target: "events", "Event channel closed");
                    break;
                }
            }
        }

        info!(target: "events", "Event handler task stopped");
    });

    // Run the main client loop
    run_client_loop(client, shutdown_rx).await;

    // Wait for event handler task to finish with a timeout
    info!(target: "events", "Waiting for event handler task to finish");
    let timeout = tokio::time::Duration::from_secs(1);
    match tokio::time::timeout(timeout, event_task).await {
        Ok(Ok(())) => {
            info!(target: "events", "Event handler task finished gracefully");
        }
        Ok(Err(e)) => {
            error!(target: "events", "Event handler task panicked: {}", e);
        }
        Err(_) => {
            info!(target: "events", "Event handler task did not finish within timeout, continuing shutdown");
        }
    }
}

/// Run the main client network loop.
///
/// The loop itself lives in `gromnie-client::client::driver` so every embedder
/// (runner, TUI, headless facade) drives the client identically. This wrapper
/// only owns signal wiring.
async fn run_client_loop(
    client: Arc<RwLock<Client>>,
    mut shutdown_rx: Option<tokio::sync::watch::Receiver<bool>>,
) {
    use tracing::error;

    // Note: We don't call client.connect() here anymore - the client starts in
    // Connecting state and the loop handles retries.

    // Wait before sending initial LoginRequest (to make UI progress visible)
    let handle = gromnie_client::client::spawn_client_loop(
        client,
        std::time::Duration::from_millis(gromnie_client::client::UI_DELAY_MS),
    )
    .await;

    // Ctrl+C handling stays in the runner: `gromnie-client` deliberately does
    // not depend on tokio's `signal` feature, which its wasm32 build cannot
    // support. So when the caller supplies no shutdown channel we own one and
    // drive it from a Ctrl+C watcher.
    let shutdown_tx = handle.shutdown_sender();
    match shutdown_rx.take() {
        Some(mut rx) => {
            tokio::spawn(async move {
                if rx.changed().await.is_ok() {
                    info!("External shutdown signal received");
                    let _ = shutdown_tx.send(true);
                }
            });
        }
        None => {
            tokio::spawn(async move {
                if tokio::signal::ctrl_c().await.is_ok() {
                    info!("Received Ctrl+C, shutting down gracefully...");
                    let _ = shutdown_tx.send(true);
                }
            });
        }
    }

    // `join()` requests shutdown before waiting, which would stop the client
    // immediately after it starts. Wait for the loop's own exit instead; the
    // signal wiring above (or the client itself) is what terminates it.
    match handle.wait_for_exit().await {
        Some(reason) => info!(target: "net", "Client network loop exited: {reason:?}"),
        None => error!(target: "net", "Client network loop stopped without reporting a reason"),
    }
}

/// Create a new EventBusManager for managing a shared event bus
pub fn create_event_bus_manager() -> EventBusManager {
    EventBusManager::new(100)
}

/// Run multiple clients with coordinated lifecycle
///
/// This function:
/// - Spawns the specified number of clients with rate limiting
/// - Optionally shares a single event bus across all clients
/// - Collects statistics across all clients
/// - Handles graceful shutdown for all clients
///
/// # Arguments
/// * `config` - Multi-client configuration (server address, num clients, etc.)
/// * `consumer_factory` - Factory for creating consumers per client
/// * `client_config_generator` - Function to generate client config for each client ID
/// * `shutdown_rx` - Optional shutdown signal receiver
///
/// # Returns
/// Statistics collected during the run
pub async fn run_multi_client<G>(
    config: MultiClientConfig,
    consumer_factory: Arc<dyn MultiClientConsumerFactory>,
    client_config_generator: G,
    shutdown_rx: Option<watch::Receiver<bool>>,
    transport_factory: Option<TransportFactory>,
) -> Arc<MultiClientStats>
where
    G: Fn(u32) -> ClientConfig + Send + Sync + 'static,
{
    let stats = Arc::new(MultiClientStats::default());
    let (local_shutdown_tx, local_shutdown_rx) = watch::channel(false);

    // Use provided shutdown channel or create our own
    let shutdown_rx = shutdown_rx.unwrap_or(local_shutdown_rx);

    // Create shared event bus if configured
    let shared_event_bus = if config.shared_event_bus {
        Some(Arc::new(EventBusManager::new(100)))
    } else {
        None
    };

    let mut join_handles = vec![];
    let _start_time = Instant::now();

    info!(
        "Starting multi-client run: {} clients to {}",
        config.num_clients, config.server_address
    );
    info!(
        "Rate limiting: {} ms between connections",
        config.spawn_interval_ms
    );

    // Spawn client tasks
    for client_id in 0..config.num_clients {
        stats.attempted.fetch_add(1, Ordering::SeqCst);

        let client_config = client_config_generator(client_id);
        let event_bus_manager = shared_event_bus
            .clone()
            .unwrap_or_else(|| Arc::new(EventBusManager::new(100)));

        let consumer_factory = consumer_factory.clone();
        let stats = stats.clone();
        let mut shutdown_rx = shutdown_rx.clone();
        let spawn_interval = config.spawn_interval_ms;
        let transport_factory = transport_factory.clone();

        let handle = tokio::spawn(async move {
            // Rate limiting: stagger client connections
            let sleep_duration = Duration::from_millis(client_id as u64 * spawn_interval);
            tokio::select! {
                _ = tokio::time::sleep(sleep_duration) => {
                    // Sleep completed normally, proceed with client connection
                }
                _ = shutdown_rx.changed() => {
                    // Shutdown signal received during sleep, exit early
                    return;
                }
            }

            // Create the consumer for this client
            let (raw_event_tx, raw_event_rx) = event_queue();

            // Spawn EventWrapper to bridge client events to event bus
            let event_wrapper =
                EventWrapper::new(client_config.id, event_bus_manager.event_bus.clone());
            tokio::spawn(async move {
                event_wrapper.run(raw_event_rx).await;
            });

            // Subscribe to the event bus for the consumer
            let event_rx = event_bus_manager.subscribe();

            // Create the client
            let (client, action_tx) =
                create_client_from_config(&client_config, raw_event_tx, transport_factory.as_ref())
                    .await;

            // Wrap client in Arc<RwLock<>> for shared access
            let client = Arc::new(RwLock::new(client));

            // Mark that we successfully spawned this client
            stats.spawned.fetch_add(1, Ordering::SeqCst);

            // Create the event consumer
            let event_consumer =
                consumer_factory.create_consumer(client_config.id, &client_config, action_tx);

            // Run the client
            run_client_internal(client, event_rx, event_consumer, Some(shutdown_rx)).await;
        });

        join_handles.push(handle);
    }

    info!("All clients spawned, waiting for events...");

    // Wait for Ctrl+C or external shutdown
    match tokio::signal::ctrl_c().await {
        Ok(()) => {
            info!("Received Ctrl+C, shutting down all clients...");
            info!("Press Ctrl+C again to force quit");
            let _ = local_shutdown_tx.send(true);
        }
        Err(e) => {
            error!("Failed to listen for Ctrl+C: {}", e);
        }
    }

    // Wait for all client tasks to complete with timeout or second Ctrl+C
    let shutdown_timeout = Duration::from_secs(5);
    let wait_future = async {
        for (idx, handle) in join_handles.into_iter().enumerate() {
            match handle.await {
                Ok(_) => {
                    // Task completed normally
                }
                Err(e) => {
                    // Task panicked or was cancelled
                    stats.task_failures.fetch_add(1, Ordering::SeqCst);
                    if e.is_panic() {
                        error!("[Client {}] Task panicked: {:?}", idx, e);
                    } else {
                        error!("[Client {}] Task was cancelled", idx);
                    }
                }
            }
        }
    };

    tokio::select! {
        _ = wait_future => {
            info!("All clients shut down gracefully");
        }
        _ = tokio::time::sleep(shutdown_timeout) => {
            info!("Shutdown timeout reached, forcing exit");
        }
        _ = tokio::signal::ctrl_c() => {
            info!("Second Ctrl+C received, forcing immediate exit");
        }
    }

    stats
}

/// Result from running clients
pub enum RunResult {
    /// Single client completed
    Single,
    /// Multi-client run completed with statistics
    Multi(Arc<MultiClientStats>),
}

/// Builder for creating consumers for each client
///
/// This trait provides a flexible way to create consumers for each client,
/// whether single or multi-client mode.
pub trait ConsumerBuilder: Send + Sync {
    /// Create a consumer for a single client
    fn build(
        &self,
        client_id: u32,
        client_config: &ClientConfig,
        action_tx: mpsc::UnboundedSender<gromnie_events::SimpleClientAction>,
    ) -> Box<dyn EventConsumer>;
}

/// Type alias for consumer factory closure
type ConsumerFactoryFn = dyn Fn(
        u32,
        &ClientConfig,
        mpsc::UnboundedSender<gromnie_events::SimpleClientAction>,
    ) -> Box<dyn EventConsumer>
    + Send
    + Sync;

/// Adapter for closure-based consumer builders
pub struct FnConsumerBuilder {
    f: Box<ConsumerFactoryFn>,
}

impl FnConsumerBuilder {
    pub fn new<F>(f: F) -> Self
    where
        F: Fn(
                u32,
                &ClientConfig,
                mpsc::UnboundedSender<gromnie_events::SimpleClientAction>,
            ) -> Box<dyn EventConsumer>
            + Send
            + Sync
            + 'static,
    {
        Self { f: Box::new(f) }
    }
}

impl ConsumerBuilder for FnConsumerBuilder {
    fn build(
        &self,
        client_id: u32,
        client_config: &ClientConfig,
        action_tx: mpsc::UnboundedSender<gromnie_events::SimpleClientAction>,
    ) -> Box<dyn EventConsumer> {
        (self.f)(client_id, client_config, action_tx)
    }
}

/// Unified client runner
///
/// This function handles both single-client and multi-client runs based on the config.
///
/// # Arguments
/// * `config` - Run configuration (single or multi-client)
/// * `consumer_builder` - Builder for creating consumers per client
/// * `client_config_generator` - Optional function to generate client config for each client ID (multi-client only)
/// * `shutdown_rx` - Optional shutdown signal receiver
///
/// # Returns
/// Run result with statistics for multi-client runs
pub async fn run<B, G>(
    config: RunConfig,
    consumer_builder: B,
    client_config_generator: Option<G>,
    shutdown_rx: Option<watch::Receiver<bool>>,
) -> RunResult
where
    B: ConsumerBuilder + 'static,
    G: Fn(u32) -> ClientConfig + Send + Sync + 'static,
{
    match config {
        RunConfig::Single { client } => {
            let event_bus_manager = Arc::new(EventBusManager::new(100));

            let (raw_event_tx, raw_event_rx) = event_queue();

            let event_wrapper = EventWrapper::new(client.id, event_bus_manager.event_bus.clone());
            tokio::spawn(async move {
                event_wrapper.run(raw_event_rx).await;
            });

            let event_rx = event_bus_manager.subscribe();

            let (client_obj, action_tx) =
                create_client_from_config(&client, raw_event_tx, None).await;

            // Wrap client in Arc<RwLock<>> for shared access
            let client_obj = Arc::new(RwLock::new(client_obj));

            let event_consumer = consumer_builder.build(client.id, &client, action_tx);

            run_client_internal(client_obj, event_rx, event_consumer, shutdown_rx).await;

            RunResult::Single
        }
        RunConfig::Multi {
            server_address,
            num_clients,
            spawn_interval_ms,
            shared_event_bus,
        } => {
            let multi_config = MultiClientConfig {
                server_address,
                num_clients,
                spawn_interval_ms,
                shared_event_bus,
            };

            // Create an adapter from ConsumerBuilder to MultiClientConsumerFactory
            struct Adapter<T> {
                inner: T,
            }

            impl<T: ConsumerBuilder> MultiClientConsumerFactory for Adapter<T> {
                fn create_consumer(
                    &self,
                    client_id: u32,
                    client_config: &ClientConfig,
                    action_tx: mpsc::UnboundedSender<gromnie_events::SimpleClientAction>,
                ) -> Box<dyn EventConsumer> {
                    self.inner.build(client_id, client_config, action_tx)
                }
            }

            let factory = Adapter {
                inner: consumer_builder,
            };

            let stats = match client_config_generator {
                Some(config_gen) => {
                    run_multi_client(
                        multi_config,
                        Arc::new(factory),
                        config_gen,
                        shutdown_rx,
                        None,
                    )
                    .await
                }
                None => {
                    let default_gen = |id| {
                        ClientConfig::new(
                            id,
                            "localhost:9000".to_string(),
                            format!("client_{}", id),
                            format!("client_{}", id),
                        )
                        .with_reconnect(Default::default())
                    };
                    run_multi_client(
                        multi_config,
                        Arc::new(factory),
                        default_gen,
                        shutdown_rx,
                        None,
                    )
                    .await
                }
            };

            RunResult::Multi(stats)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gromnie_client::client::Client;
    use gromnie_client::transport::{ClientTransport, TransportChannel, TransportFuture};
    use std::net::SocketAddr;
    use std::sync::Arc;
    use tokio::sync::{RwLock, mpsc, watch};

    /// A transport that accepts sends but never delivers a server response.
    struct PendingTransport;

    impl ClientTransport for PendingTransport {
        fn send<'a>(
            &'a mut self,
            _server: &'a gromnie_client::client::ServerInfo,
            _channel: TransportChannel,
            _bytes: Vec<u8>,
        ) -> TransportFuture<'a, ()> {
            Box::pin(async { Ok(()) })
        }

        fn recv<'a>(&'a mut self, _buf: &'a mut [u8]) -> TransportFuture<'a, (usize, SocketAddr)> {
            Box::pin(std::future::pending())
        }
    }

    #[tokio::test]
    async fn runner_does_not_stop_the_client_immediately() {
        let (raw_event_tx, _raw_event_rx) = event_queue();
        let (client, _action_tx) = Client::new_with_transport(
            0,
            "127.0.0.1:9000".to_string(),
            "account".to_string(),
            "password".to_string(),
            None,
            raw_event_tx,
            false,
            Box::new(PendingTransport),
        )
        .await;
        let client = Arc::new(RwLock::new(client));
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let runner = tokio::spawn(run_client_loop(client, Some(shutdown_rx)));

        // `ClientHandle::join()` used to request shutdown before waiting. It
        // exits shortly after the driver's UI delay, so staying alive past that
        // proves the runner waits for an external signal instead.
        tokio::time::sleep(tokio::time::Duration::from_millis(
            gromnie_client::client::UI_DELAY_MS + 500,
        ))
        .await;
        assert!(
            !runner.is_finished(),
            "runner stopped without a shutdown signal"
        );

        shutdown_tx.send(true).expect("shutdown receiver");
        tokio::time::timeout(tokio::time::Duration::from_secs(2), runner)
            .await
            .expect("runner did not stop after the shutdown signal")
            .expect("runner task panicked");
    }

    /// Delivers its packets as fast as the client reads them, then goes quiet.
    struct BurstTransport(std::collections::VecDeque<Vec<u8>>);

    impl ClientTransport for BurstTransport {
        fn send<'a>(
            &'a mut self,
            _server: &'a gromnie_client::client::ServerInfo,
            _channel: TransportChannel,
            _bytes: Vec<u8>,
        ) -> TransportFuture<'a, ()> {
            Box::pin(async { Ok(()) })
        }

        fn recv<'a>(&'a mut self, buf: &'a mut [u8]) -> TransportFuture<'a, (usize, SocketAddr)> {
            Box::pin(async move {
                let Some(packet) = self.0.pop_front() else {
                    return std::future::pending().await;
                };
                buf[..packet.len()].copy_from_slice(&packet);
                Ok((packet.len(), "127.0.0.1:9000".parse().unwrap()))
            })
        }
    }

    /// A packet of system messages that each say their number.
    fn numbered_messages(numbers: std::ops::Range<u32>) -> Vec<u8> {
        use asheron_rs::enums::{ChatFragmentType, GameMessageGroup, PacketHeaderFlags};
        use asheron_rs::message::S2CMessage;
        use asheron_rs::messages::s2c::CommunicationTextboxString;
        use asheron_rs::network::packet::PacketHeader;
        use asheron_rs::types::BlobFragments;
        use asheron_rs::writers::ACWritable;
        use std::io::Cursor;

        let mut body = Cursor::new(Vec::new());
        for number in numbers {
            let mut data = Vec::new();
            S2CMessage::CommunicationTextboxString(CommunicationTextboxString {
                text: number.to_string(),
                type_: ChatFragmentType::System,
            })
            .write(&mut Cursor::new(&mut data))
            .unwrap();
            BlobFragments {
                sequence: number + 1,
                id: 0x8000_0000,
                count: 1,
                size: 16 + data.len() as u16,
                index: 0,
                group: GameMessageGroup::UIQueue,
                data,
            }
            .write(&mut body)
            .unwrap();
        }
        let body = body.into_inner();
        let mut header = PacketHeader::with_flags(PacketHeaderFlags::BLOB_FRAGMENTS);
        header.size = body.len() as u16;
        let mut packet = Cursor::new(Vec::new());
        header.write(&mut packet).unwrap();
        let mut packet = packet.into_inner();
        packet.extend(body);
        packet
    }

    struct Collect(mpsc::UnboundedSender<gromnie_events::ProtocolEvent>);

    impl EventConsumer for Collect {
        fn handle_event(&mut self, envelope: EventEnvelope) {
            if let crate::event_bus::EventType::Protocol(event) = envelope.event {
                let _ = self.0.send(event);
            }
        }
    }

    async fn burst_reaches_the_consumer() {
        const MESSAGES: u32 = 2_500;
        let packets = (0..MESSAGES)
            .step_by(10)
            .map(|first| numbered_messages(first..first + 10))
            .collect();

        let manager = EventBusManager::new(100);
        let (raw_event_tx, raw_event_rx) = event_queue();
        tokio::spawn(EventWrapper::new(0, manager.event_bus.clone()).run(raw_event_rx));
        let event_rx = manager.subscribe();
        let (client, _action_tx) = Client::new_with_transport(
            0,
            "127.0.0.1:9000".to_string(),
            "account".to_string(),
            "password".to_string(),
            None,
            raw_event_tx,
            false,
            Box::new(BurstTransport(packets)),
        )
        .await;
        let (seen_tx, mut seen_rx) = mpsc::unbounded_channel();
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let runner = tokio::spawn(run_client_internal(
            Arc::new(RwLock::new(client)),
            event_rx,
            Box::new(Collect(seen_tx)),
            Some(shutdown_rx),
        ));

        let mut seen = Vec::new();
        while let Ok(Some(event)) =
            tokio::time::timeout(Duration::from_secs(3), seen_rx.recv()).await
        {
            seen.push(event);
        }
        runner.abort();
        assert_eq!(seen.len() as u32, MESSAGES, "events that arrived");
    }

    #[tokio::test]
    async fn no_event_is_lost_in_a_burst_on_one_thread() {
        burst_reaches_the_consumer().await;
    }
}
