mod character_gen;
mod client_naming;
mod client_runner;
pub mod client_runner_builder;
mod event_consumer;
mod event_reader;
pub mod logging;

pub use character_gen::CharacterBuilder;
pub use client_naming::{ClientNaming, decode_client_id, encode_client_id};
pub use client_runner::{
    ClientConfig, ConsumerBuilder, FnConsumerBuilder, FnConsumerFactory, MultiClientConfig,
    MultiClientConsumerFactory, MultiClientStats, RunConfig, RunResult, TransportFactory, run,
    run_client, run_client_with_action_channel, run_multi_client,
};
pub use client_runner_builder::{
    BuildError, ClientMode, ClientRunner, ClientRunnerBuilder, ConsumerContext, ConsumerFactory,
    RunResult as BuilderRunResult,
};
pub use event_consumer::{
    AutoLoginConsumer, AutoLoginState, CompositeConsumer, DiscordConsumer, EventConsumer,
    LoggingConsumer, StatsConsumer, TuiConsumer, TuiEvent, UptimeData,
};
pub use gromnie_events::{
    ClientStateEvent, EventContext, EventEnvelope, EventSource, EventType, ScriptEventType,
    SystemEvent,
};
