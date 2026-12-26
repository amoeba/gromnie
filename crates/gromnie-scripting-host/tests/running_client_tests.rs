//! Scripts that call the host while the client's loop runs. The loop holds the client's
//! lock nearly all the time, since it also does so while it waits for a packet.

use std::io::Cursor;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use asheron_rs::enums::{
    ChatFragmentType, GameAction, GameMessageGroup, PacketHeaderFlags, S2CMessage as Opcode,
    TradeSide,
};
use asheron_rs::gameactions::TradeAcceptTrade;
use asheron_rs::gameevents::{TradeAddToTrade, TradeRegisterTrade, TradeRemoveFromTrade};
use asheron_rs::message::{GameEventMessage, S2CMessage};
use asheron_rs::messages::s2c::CommunicationTextboxString;
use asheron_rs::network::packet::PacketHeader;
use asheron_rs::readers::ACDataType;
use asheron_rs::types::{BlobFragments, ObjectId};
use asheron_rs::writers::ACWritable;
use gromnie_client::client::{
    Client, ClientHandle, ServerInfo, SimpleClientAction, event_queue, spawn_client_loop,
};
use gromnie_client::config::scripting_config::ScriptingConfig;
use gromnie_client::transport::{ClientTransport, TransportChannel, TransportFuture};
use gromnie_events::{
    ClientEvent, EventConsumer, EventContext, EventEnvelope, EventSource, EventType,
};
use gromnie_scripting_host::{ScriptConsumer, create_script_consumer};
use tokio::sync::{RwLock, mpsc};

const PLAYER: u32 = 0x5000_0001;
const PARTNER: u32 = 0x5000_0002;
const OWN_ITEM: u32 = 0x8000_0001;
const PARTNERS_ITEM: u32 = 0x8000_0002;

/// Delivers the packets it's given, then stays quiet.
struct FakeTransport {
    incoming: mpsc::UnboundedReceiver<Vec<u8>>,
    sent: mpsc::UnboundedSender<Vec<u8>>,
}

impl ClientTransport for FakeTransport {
    fn send<'a>(
        &'a mut self,
        _server: &'a ServerInfo,
        _channel: TransportChannel,
        bytes: Vec<u8>,
    ) -> TransportFuture<'a, ()> {
        let _ = self.sent.send(bytes);
        Box::pin(async { Ok(()) })
    }

    fn recv<'a>(&'a mut self, buf: &'a mut [u8]) -> TransportFuture<'a, (usize, SocketAddr)> {
        Box::pin(async move {
            let packet = self
                .incoming
                .recv()
                .await
                .ok_or(std::io::ErrorKind::ConnectionReset)?;
            buf[..packet.len()].copy_from_slice(&packet);
            Ok((packet.len(), "127.0.0.1:9000".parse().unwrap()))
        })
    }
}

/// A client that's connected to a server and runs scripts, as the runner sets it up.
struct Game {
    server: mpsc::UnboundedSender<Vec<u8>>,
    sent: mpsc::UnboundedReceiver<Vec<u8>>,
    /// What scripts log, among other things
    actions: mpsc::UnboundedReceiver<SimpleClientAction>,
    next_sequence: u32,
    _client: ClientHandle,
}

impl Game {
    async fn start(script: &str) -> Self {
        let (server, incoming) = mpsc::unbounded_channel();
        let (sent_tx, sent) = mpsc::unbounded_channel();
        let (event_tx, mut events) = event_queue();
        let (mut client, _) = Client::new_with_transport(
            1,
            "127.0.0.1:9000".to_string(),
            "acct".to_string(),
            "pw".to_string(),
            None,
            event_tx,
            false,
            Box::new(FakeTransport {
                incoming,
                sent: sent_tx,
            }),
        )
        .await;
        client.set_ui_delay(Duration::ZERO);
        let (action_tx, actions) = mpsc::unbounded_channel();
        let scripts = script_dir(script);
        let config = ScriptingConfig {
            enabled: true,
            script_dir: Some(scripts.path().to_path_buf()),
            hot_reload: false,
            ..Default::default()
        };
        let mut scripting: ScriptConsumer =
            create_script_consumer(client.link(), action_tx, &config);
        tokio::spawn(async move {
            let _scripts = scripts;
            while let Some(event) = events.recv().await {
                if let Some(event) = envelope(event) {
                    scripting.handle_event(event);
                }
            }
        });

        let mut game = Self {
            server,
            sent,
            actions,
            next_sequence: 1,
            _client: spawn_client_loop(Arc::new(RwLock::new(client)), Duration::ZERO).await,
        };
        game.wait_for_log("loaded").await;
        let mut connect_request = PacketHeader::with_flags(PacketHeaderFlags::CONNECT_REQUEST);
        connect_request.size = 32;
        game.send_packet(connect_request, &[0; 32]);
        game
    }

    fn send_packet(&self, header: PacketHeader, body: &[u8]) {
        let mut packet = Vec::new();
        header.write(&mut Cursor::new(&mut packet)).unwrap();
        packet.extend_from_slice(body);
        self.server.send(packet).unwrap();
    }

    /// Have the server send these in one packet, which the client handles in one go.
    fn hear(&mut self, messages: &[Vec<u8>]) {
        let mut body = Vec::new();
        for data in messages {
            let fragment = BlobFragments {
                sequence: self.next_sequence,
                id: 0x8000_0000,
                count: 1,
                size: 16 + data.len() as u16,
                index: 0,
                group: GameMessageGroup::UIQueue,
                data: data.clone(),
            };
            self.next_sequence += 1;
            let mut bytes = Vec::new();
            fragment.write(&mut Cursor::new(&mut bytes)).unwrap();
            body.extend(bytes);
        }
        let mut header = PacketHeader::with_flags(PacketHeaderFlags::BLOB_FRAGMENTS);
        header.size = body.len() as u16;
        self.send_packet(header, &body);
    }

    /// Wait until a script logs something with this in it.
    async fn wait_for_log(&mut self, text: &str) -> String {
        let logged = async {
            loop {
                match self.actions.recv().await {
                    Some(SimpleClientAction::LogScriptMessage { message, .. })
                        if message.contains(text) =>
                    {
                        break message;
                    }
                    Some(_) => {}
                    None => panic!("the scripts stopped before one logged {text:?}"),
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(20), logged)
            .await
            .unwrap_or_else(|_| panic!("no script logged {text:?}"))
    }

    /// The items of each trade that the client accepts, until it's quiet for a while.
    async fn accepted(&mut self) -> Vec<[Vec<u32>; 2]> {
        let mut accepted = Vec::new();
        let opcode = (GameAction::TradeAcceptTrade as u32).to_le_bytes();
        while let Ok(Some(packet)) =
            tokio::time::timeout(Duration::from_millis(500), self.sent.recv()).await
        {
            // The packet's header, the fragment's and the message's opcode and sequence
            // come first.
            let action = 20 + 16 + 8;
            if packet.get(action..action + 4) != Some(&opcode[..]) {
                continue;
            }
            let trade = TradeAcceptTrade::read(&mut Cursor::new(&packet[action + 4..])).unwrap();
            let trade = trade.contents;
            assert_eq!(trade.partner_id, ObjectId(PARTNER));
            accepted.push(
                [trade.items, trade.partner_items]
                    .map(|items| items.list.iter().map(|item| item.object_id.0).collect()),
            );
        }
        accepted
    }
}

/// A directory with only this script, from `tests/scripting`.
fn script_dir(script: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/scripting");
    let name = PathBuf::from(script);
    std::fs::copy(
        source.join(&name),
        dir.path().join(name.file_name().unwrap()),
    )
    .unwrap();
    dir
}

/// Pass on an event the way that the runner does. The tests don't need system events.
fn envelope(event: ClientEvent) -> Option<EventEnvelope> {
    let event = match event {
        ClientEvent::Protocol(event) => EventType::Protocol(event),
        ClientEvent::State(event) => EventType::State(event),
        ClientEvent::System(_) => return None,
    };
    let context = EventContext::new(1, 0);
    Some(EventEnvelope::new(event, context, EventSource::Network))
}

fn chat(text: &str) -> Vec<u8> {
    let message = S2CMessage::CommunicationTextboxString(CommunicationTextboxString {
        text: text.to_string(),
        type_: ChatFragmentType::Default,
    });
    let mut data = Vec::new();
    message.write(&mut Cursor::new(&mut data)).unwrap();
    data
}

fn game_event(event: GameEventMessage) -> Vec<u8> {
    let mut data = Vec::new();
    for value in [Opcode::OrderedGameEvent as u32, PLAYER, 1] {
        data.extend_from_slice(&value.to_le_bytes());
    }
    let mut payload = Vec::new();
    event.write(&mut Cursor::new(&mut payload)).unwrap();
    data.extend(payload);
    data
}

fn trade_started() -> Vec<u8> {
    game_event(GameEventMessage::TradeRegisterTrade(TradeRegisterTrade {
        initiator_id: ObjectId(PLAYER),
        partner_id: ObjectId(PARTNER),
        stamp: 42.5,
    }))
}

fn item_added(id: u32, side: TradeSide) -> Vec<u8> {
    game_event(GameEventMessage::TradeAddToTrade(TradeAddToTrade {
        object_id: ObjectId(id),
        side,
        slot: 0,
    }))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_reads_the_state_of_a_running_client() {
    let mut game = Game::start("test_script.wasm").await;
    for _ in 0..3 {
        game.hear(&[chat("tell state")]);
        let state = game.wait_for_log("State: ").await;
        assert!(state.contains("AuthConnect"), "{state}");
        assert!(state.contains("Connecting"), "{state}");
    }
}

/// WASI blocks for this, which isn't allowed everywhere in async code.
#[tokio::test(flavor = "multi_thread")]
async fn a_script_that_prints_goes_on() {
    let mut game = Game::start("test_script.wasm").await;
    game.hear(&[chat("print"), chat("tell state")]);
    game.wait_for_log("State: ").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_accepts_the_trade_of_a_running_client() {
    let mut game = Game::start("test_script.wasm").await;
    game.hear(&[
        trade_started(),
        item_added(OWN_ITEM, TradeSide::Self_),
        item_added(PARTNERS_ITEM, TradeSide::Partner),
        chat("accept trade"),
    ]);
    assert_eq!(
        game.accepted().await,
        [[vec![OWN_ITEM], vec![PARTNERS_ITEM]]]
    );
}

/// ACE doesn't look at the items in an accept, so sending one for what was offered
/// before would give the player's items away for something else.
#[tokio::test(flavor = "multi_thread")]
async fn a_script_does_not_accept_a_change_that_it_has_not_seen() {
    let mut game = Game::start("test_script.wasm").await;
    let taken_back = TradeRemoveFromTrade {
        object_id: ObjectId(PARTNERS_ITEM),
        side: TradeSide::Partner,
    };
    // The client knows of the last change before it can send anything.
    game.hear(&[
        trade_started(),
        item_added(OWN_ITEM, TradeSide::Self_),
        item_added(PARTNERS_ITEM, TradeSide::Partner),
        chat("accept trade"),
        game_event(GameEventMessage::TradeRemoveFromTrade(taken_back)),
    ]);
    assert!(game.accepted().await.is_empty());

    game.hear(&[chat("accept trade")]);
    assert_eq!(game.accepted().await, [[vec![OWN_ITEM], vec![]]]);
}

/// The script is `tests/scripting/examples/complete_script.rs`.
#[tokio::test(flavor = "multi_thread")]
async fn the_example_in_the_docs_gets_events() {
    let mut game = Game::start("examples/complete_script.wasm").await;
    game.hear(&[chat("Welcome to Asheron's Call")]);
    game.wait_for_log("Server: Welcome to Asheron's Call").await;
}

#[test]
fn the_example_in_the_docs_is_the_one_that_is_tested() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // Git may check them out with other line ends on Windows.
    let read = |path| {
        let text = std::fs::read_to_string(root.join(path)).unwrap();
        text.replace("\r\n", "\n")
    };
    let docs = read("docs/scripting.md");
    let example = read("tests/scripting/examples/complete_script.rs");
    assert!(docs.contains(&format!("```rs\n{example}```\n")));
}
