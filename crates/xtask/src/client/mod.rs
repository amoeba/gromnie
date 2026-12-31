//! Runs the real Asheron's Call client against a local gromnie-server, and
//! lets a script or an agent see and control it.
//!
//! alembic launches the client in Wine. Input goes through
//! `gromnie-client-driver`, which runs in the same Wine prefix and posts window
//! messages to the client, so it works in the background. On macOS, the system
//! captures the client's window, even behind others. On Linux, each client has a
//! virtual display of its own, which is captured instead.
//!
//! The client refuses to start twice in one Wine prefix. So each player gets a
//! clone of the prefix, which also keeps the harness away from your own client.

mod display;
mod parse;
mod picture;
#[cfg(unix)]
mod shared;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use image::RgbaImage;
use serde::{Deserialize, Serialize};

use display::Display;
use parse::WineWindow;

const LINUX: bool = cfg!(target_os = "linux");
/// The input driver's target, its linker and how to install that. The game has
/// 32 bits, and on Linux its Wine prefix may not run anything else.
const DRIVER: [&str; 3] = if LINUX {
    [
        "i686-pc-windows-gnu",
        "i686-w64-mingw32-gcc",
        "sudo apt install gcc-mingw-w64-i686 (it links the Windows input driver)",
    ]
} else {
    [
        "x86_64-pc-windows-gnu",
        "x86_64-w64-mingw32-gcc",
        "brew install mingw-w64 (it links the Windows input driver)",
    ]
};
const WINE: &str = if LINUX { "wine" } else { "wine64" };
const SERVER: &str = "gromnie-server";
/// Which DLLs Wine uses on Linux. Its menu builder would change your desktop's
/// menus and file types. Direct3D is Wine's own, which draws with the processor.
const OVERRIDES: &str = "winemenubuilder.exe=d;d3d9,*d3d9=b";
/// The same with the prefix's DXVK, which draws with a graphics card.
const GPU_OVERRIDES: &str = "winemenubuilder.exe=d;d3d9,*d3d9=n";
const HOST: Ipv4Addr = Ipv4Addr::LOCALHOST;
const FIRST_PORT: u16 = 9100;
const DEFAULT_PLAYER: &str = "harness";

/// Finds a process's largest normal window. `screencapture` needs its id.
const FIND_MAC_WINDOW: &str = r#"
ObjC.import("CoreGraphics");
function run([pid]) {
  const all = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo(0, 0)));
  const area = w => w.kCGWindowBounds.Width * w.kCGWindowBounds.Height;
  const [window] = all
    .filter(w => w.kCGWindowOwnerPID == pid && w.kCGWindowLayer == 0 && w.kCGWindowIsOnscreen)
    .sort((a, b) => area(b) - area(a));
  if (!window) return "";
  const { Width, Height } = window.kCGWindowBounds;
  return `${window.kCGWindowNumber} ${Width} ${Height}`;
}
"#;

#[derive(Args)]
pub struct ClientArgs {
    /// Which player's client to use. Each has their own account and client
    #[arg(long = "as", global = true, value_name = "PLAYER")]
    player: Option<String>,
    #[command(subcommand)]
    command: ClientCommand,
}

#[derive(Subcommand)]
enum ClientCommand {
    /// Start a client at the character screen, and a server if there isn't one
    /// or --server
    Start(StartArgs),
    /// Stop one player's client, or every client and the server without --as
    Stop {
        /// Delete the clones of the Wine prefix too, to save disk space
        #[arg(long)]
        clean: bool,
    },
    /// Show whether the server and the clients are running
    Status,
    /// Save a PNG of the client. Its pixels are the coordinates `click` takes
    Screenshot {
        /// Where to save it [default: target/client-harness/PLAYER.png]
        path: Option<PathBuf>,
    },
    /// Click a point in the client
    Click {
        x: u16,
        y: u16,
        #[arg(long)]
        right: bool,
        #[arg(long)]
        double: bool,
    },
    /// Drag from one point to another with the left button
    Drag { x1: u16, y1: u16, x2: u16, y2: u16 },
    /// Type text into whatever has the cursor
    Type { text: String },
    /// Press a key, such as w, enter, esc or f1
    Key {
        name: String,
        /// How long to hold it, for walking and turning
        #[arg(long, default_value_t = 80)]
        hold_ms: u64,
    },
    /// Say a line, or run a command such as "@tell Bob, hi"
    Chat { text: String },
    /// From the character screen, create a character and enter the world
    CreateCharacter { name: String },
    /// From the character screen, enter the world with the selected character
    EnterWorld,
}

#[derive(Args)]
struct StartArgs {
    /// Forget the accounts and characters from earlier runs. Only when no
    /// server is running
    #[arg(long)]
    fresh: bool,
    /// The login port for a new server [default: 9100, or the next free one]. It uses
    /// the port after it too
    #[arg(long)]
    port: Option<u16>,
    /// Join your own server on another computer instead, such as 192.168.1.5:9100. It
    /// gets accounts with a password that everyone knows, so never name a public one
    #[arg(long, value_name = "IP:PORT", conflicts_with_all = ["fresh", "port"])]
    server: Option<SocketAddrV4>,
    #[arg(long, env = "GROMNIE_WINE", default_value = WINE)]
    wine: String,
    /// The prefix to clone [default: ~/.local/share/wineprefixes/asherons-call]
    #[arg(long, env = "GROMNIE_WINEPREFIX")]
    wine_prefix: Option<PathBuf>,
    /// The client's path inside Wine
    #[arg(
        long,
        env = "GROMNIE_CLIENT_PATH",
        default_value = r"C:\Turbine\Asheron's Call\acclient.exe"
    )]
    client_path: String,
    /// On Linux, draw with this graphics card instead of the processor. Part of its
    /// name, such as RENOIR. The prefix needs DXVK
    #[arg(long, env = "GROMNIE_GPU")]
    gpu: Option<String>,
}

/// What `start` launched, saved for the commands that follow.
#[derive(Serialize, Deserialize)]
struct Session {
    /// `None` if the server runs elsewhere. Then it isn't ours to stop
    server_pid: Option<u32>,
    #[serde(default = "local")] // So that `stop` works on sessions from older versions
    host: Ipv4Addr,
    port: u16,
    wine: String,
    /// By player name
    clients: BTreeMap<String, Client>,
}

/// One player's client, in a Wine prefix of its own.
#[derive(Serialize, Deserialize, Clone)]
struct Client {
    player: String,
    #[serde(default = "local")]
    host: Ipv4Addr,
    port: u16,
    wine: String,
    /// The input driver, wherever cargo put it
    #[serde(default)] // So that `stop` works on sessions from older versions
    driver: PathBuf,
    /// The window handle and process id in Wine, once it has a window
    window: u32,
    wine_pid: u32,
    /// Only on Linux, once it's open
    #[serde(default)]
    display: Option<Display>,
    #[serde(default)]
    gpu: Option<String>,
}

pub fn run(args: ClientArgs) -> Result<()> {
    if !cfg!(any(target_os = "macos", target_os = "linux")) {
        bail!("the client harness only works on macOS and Linux");
    }
    let named = args.player;
    let player = named.clone().unwrap_or_else(|| DEFAULT_PLAYER.to_owned());
    parse::check_player(&player)?;
    let client = || Session::load()?.client(&player);

    match args.command {
        ClientCommand::Start(args) => start(args, &player),
        ClientCommand::Stop { clean } => stop(named.as_deref(), clean),
        ClientCommand::Status => status(),
        ClientCommand::Screenshot { path } => {
            let path = match path {
                Some(path) => path,
                None => dir()?.join(format!("{player}.png")),
            };
            client()?.screenshot(&path)
        }
        ClientCommand::Click {
            x,
            y,
            right,
            double,
        } => client()?.click(x, y, right, if double { 2 } else { 1 }),
        ClientCommand::Drag { x1, y1, x2, y2 } => client()?.drag((x1, y1), (x2, y2)),
        ClientCommand::Type { text } => client()?.type_text(&text),
        ClientCommand::Key { name, hold_ms } => client()?.key(&name, hold_ms),
        ClientCommand::Chat { text } => client()?.chat(&text),
        ClientCommand::CreateCharacter { name } => client()?.create_character(&name),
        ClientCommand::EnterWorld => client()?.enter_world(),
    }
}

fn local() -> Ipv4Addr {
    HOST
}

fn dir() -> Result<PathBuf> {
    Ok(crate::project_root()?.join("target/client-harness"))
}

fn session_file() -> Result<PathBuf> {
    Ok(dir()?.join("session.json"))
}

fn server_log() -> Result<PathBuf> {
    Ok(dir()?.join("server.log"))
}

/// What all checkouts share.
fn cache_dir() -> Result<PathBuf> {
    let dir = dirs::cache_dir().context("couldn't find your cache folder")?;
    Ok(dir.join("gromnie"))
}

/// Waits until nobody else has the lock. It's ours until the file is dropped.
fn lock(path: &Path) -> Result<File> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let file = File::create(path)?;
    file.lock()?;
    Ok(file)
}

fn start(args: StartArgs, player: &str) -> Result<()> {
    crate::require_command("alembic", "see https://github.com/amoeba/alembic")?;
    let [driver_target, linker, install_linker] = DRIVER;
    crate::require_command(linker, install_linker)?;
    if LINUX {
        crate::require_binary("Xvfb", "sudo apt install xvfb")?;
    }
    crate::ensure_rust_target(driver_target)?;
    let source = match &args.wine_prefix {
        Some(prefix) => prefix.clone(),
        None => dirs::home_dir()
            .context("couldn't find your home folder")?
            .join(".local/share/wineprefixes/asherons-call"),
    };
    if !source.is_dir() {
        bail!(
            "there's no Wine prefix at {}. Set --wine-prefix",
            source.display()
        );
    }

    // Before the server starts, which would keep running if this fails.
    let driver = build(&["-p", "gromnie-client-driver", "--target", driver_target])?;

    let running = match Session::load() {
        Ok(session) if session.server_running()? => Some(session),
        // The server is gone, so its clients are no use.
        Ok(session) => {
            session.stop()?;
            None
        }
        Err(_) => None,
    };
    let joining = running.is_some();
    let mut session = match running {
        Some(session) => {
            if args.fresh {
                bail!("--fresh needs a new server. Run `cargo xtask client stop` first");
            }
            if args.port.is_some_and(|port| port != session.port) {
                bail!("a server is already running on port {}", session.port);
            }
            if args
                .server
                .is_some_and(|server| server != session.address())
            {
                bail!(
                    "the other clients use {}. Run `cargo xtask client stop` first",
                    session.address()
                );
            }
            if let Some(client) = session.clients.get(player) {
                if client.pid()?.is_some() {
                    bail!("{player} is already playing. Choose another name with --as");
                }
                client.stop()?;
            }
            println!("Joining the server at {}.", session.address());
            session
        }
        None => match args.server {
            Some(server) => join_server(server, &args)?,
            None => start_server(&args)?,
        },
    };
    let mut client = Client {
        player: player.to_owned(),
        host: session.host,
        port: session.port,
        wine: session.wine.clone(),
        driver,
        window: 0,
        wine_pid: 0,
        display: None,
        gpu: args.gpu.clone().filter(|gpu| !gpu.is_empty()),
    };
    // Saved before it launches, so that `stop` works if the rest fails.
    session.clients.insert(player.to_owned(), client.clone());
    session.save()?;

    let launched = client.open_display().and_then(|()| {
        session.clients.insert(player.to_owned(), client.clone());
        session.save()?;
        client.launch(&source, &args.client_path)
    });
    if let Err(error) = launched {
        let stopped = if joining {
            client.stop().and_then(|()| {
                session.clients.remove(player);
                session.save()
            })
        } else {
            session.stop()
        };
        if let Err(error) = stopped {
            eprintln!("Couldn't stop everything: {error:#}");
        }
        return Err(error.context(format!("see the logs in {}", dir()?.display())));
    }
    session.clients.insert(player.to_owned(), client);
    session.save()?;
    println!("{player} is at the character screen.");
    session.print_log()
}

/// Uses a server that runs elsewhere, which we never stop.
fn join_server(server: SocketAddrV4, args: &StartArgs) -> Result<Session> {
    fs::create_dir_all(dir()?)?;
    let session = Session {
        server_pid: None,
        host: *server.ip(),
        port: server.port(),
        wine: args.wine.clone(),
        clients: BTreeMap::new(),
    };
    session.save()?;
    Ok(session)
}

fn start_server(args: &StartArgs) -> Result<Session> {
    let server = build(&["-p", "gromnie-server"])?;
    // Other checkouts choose after our server has its ports.
    let _lock = lock(&cache_dir()?.join("client-ports.lock"))?;
    let port = choose_port(args.port, FIRST_PORT)?;

    let dir = dir()?;
    let data = dir.join("data");
    if args.fresh && data.exists() {
        fs::remove_dir_all(&data)?;
    }
    fs::create_dir_all(&dir)?;
    let server = spawn(
        Command::new(server)
            .args(["run", "--host", &HOST.to_string()])
            .args(["--port", &port.to_string()])
            .env("DATA_DIR", &data)
            .env("NO_COLOR", "1"),
        &server_log()?,
    )?;
    let session = Session {
        server_pid: Some(server.id()),
        host: HOST,
        port,
        wine: args.wine.clone(),
        clients: BTreeMap::new(),
    };
    session.save()?;
    if let Err(error) = wait_for_log("listening on", 1, Duration::from_secs(10)) {
        session.stop()?;
        return Err(error);
    }
    Ok(session)
}

/// The port that was asked for, or the first free one.
fn choose_port(wanted: Option<u16>, first: u16) -> Result<u16> {
    if let Some(port) = wanted {
        check_ports(port)?;
        return Ok(port);
    }
    (first..u16::MAX)
        .step_by(2)
        .find(|port| check_ports(*port).is_ok())
        .context("there's no free port")
}

/// A server needs two ports.
fn check_ports(port: u16) -> Result<()> {
    let world_port = port.checked_add(1).context("that port is too high")?;
    for port in [port, world_port] {
        UdpSocket::bind((HOST, port))
            .with_context(|| format!("port {port} is taken. Choose another with --port"))?;
    }
    Ok(())
}

fn stop(player: Option<&str>, clean: bool) -> Result<()> {
    if !session_file()?.exists() {
        println!("Nothing to stop.");
    } else if let Some(player) = player {
        let mut session = Session::load()?;
        let has_clone = dir()?.join("prefixes").join(player).exists();
        if clean && has_clone && !session.clients.contains_key(player) {
            println!("{player} stopped earlier.");
        } else {
            session.client(player)?.stop()?;
            session.clients.remove(player);
            session.save()?;
            println!("Stopped {player}.");
        }
    } else {
        Session::load()?.stop()?;
        println!("Stopped everything.");
    }
    if clean {
        let prefixes = dir()?.join("prefixes");
        let clones = player.map_or(prefixes.clone(), |player| prefixes.join(player));
        if clones.exists() {
            fs::remove_dir_all(&clones)
                .with_context(|| format!("couldn't delete {}", clones.display()))?;
            println!("Deleted {}.", clones.display());
        }
    }
    Ok(())
}

fn status() -> Result<()> {
    let session = Session::load()?;
    let describe = |running| if running { "running" } else { "not running" };
    match session.server_pid {
        Some(_) => println!("Server: {}", describe(session.server_running()?)),
        None => println!("Server: elsewhere, at {}", session.address()),
    }
    for (player, client) in &session.clients {
        println!("{player}: {}", describe(client.pid()?.is_some()));
    }
    session.print_log()
}

impl Session {
    fn load() -> Result<Self> {
        let json = fs::read(session_file()?)
            .context("nothing is running. Start with `cargo xtask client start`")?;
        Ok(serde_json::from_slice(&json)?)
    }

    fn save(&self) -> Result<()> {
        fs::write(session_file()?, serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }

    fn client(&self, player: &str) -> Result<Client> {
        self.clients.get(player).cloned().with_context(|| {
            let players: Vec<&str> = self.clients.keys().map(String::as_str).collect();
            format!(
                "{player} isn't playing. Choose who with --as. Playing now: {}",
                players.join(", ")
            )
        })
    }

    fn address(&self) -> SocketAddrV4 {
        SocketAddrV4::new(self.host, self.port)
    }

    /// Only our own server's log is here.
    fn print_log(&self) -> Result<()> {
        if self.server_pid.is_some() {
            println!("Server log: {}", server_log()?.display());
        }
        Ok(())
    }

    /// The end of the server's command. Other checkouts have other ports.
    fn server(&self) -> String {
        format!("{SERVER} run --host {HOST} --port {}", self.port)
    }

    /// We can't tell for one that runs elsewhere, so that one counts while we have a client.
    fn server_running(&self) -> Result<bool> {
        if let Some(pid) = self.server_pid {
            return is_running(pid, &self.server());
        }
        for client in self.clients.values() {
            if client.pid()?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn stop(&self) -> Result<()> {
        // One that doesn't stop shouldn't keep the rest running.
        let clients: Vec<_> = self.clients.values().map(Client::stop).collect();
        if let Some(pid) = self.server_pid {
            end(pid, &self.server())?;
        }
        // The session stays if a client does, so that you can try again.
        clients.into_iter().collect::<Result<()>>()?;
        fs::remove_file(session_file()?)?;
        Ok(())
    }
}

impl Client {
    fn prefix(&self) -> Result<PathBuf> {
        Ok(dir()?.join("prefixes").join(&self.player))
    }

    /// On Linux, the client must never show up on your own desktop.
    fn open_display(&mut self) -> Result<()> {
        if LINUX {
            let log = dir()?.join(format!("{}-display.log", self.player));
            self.display = Some(Display::open(&dir()?, &log)?);
        }
        Ok(())
    }

    /// Launches the client in a new clone of a Wine prefix, up to the
    /// character screen.
    fn launch(&mut self, source: &Path, client_path: &str) -> Result<()> {
        fs::create_dir_all(dir()?.join("prefixes"))?;
        let prefix = self.prefix()?;
        clone_prefix(source, &prefix, &cache_dir()?.join("client-files"))?;
        self.quiet_rendering()?;
        if LINUX {
            let drivers = r"HKCU\Software\Wine\Drivers";
            // Your prefix can be set to use Wayland, which has no virtual display here.
            self.set_registry(drivers, "Graphics", "REG_SZ", "x11")?;
            // A virtual display doesn't keep sounds away from your speakers.
            self.set_registry(drivers, "Audio", "REG_SZ", "")?;
        }

        spawn(
            self.isolate(&mut Command::new("alembic"))
                .args(["exec", "--mode", "wine", "--client-path", client_path])
                // Always a server that we chose: alembic's saved servers can be live ones.
                .args(["--hostname", &self.host.to_string()])
                .args(["--port", &self.port.to_string()])
                // The server creates accounts on first login.
                .args(["--username", &self.player, "--password", "harness"])
                .args(["--launcher-path", &self.wine])
                .arg("--wine-prefix")
                .arg(&prefix)
                // Wine logs every frame otherwise.
                .args(["--env", "WINEDEBUG=-all"]),
            &dir()?.join(format!("{}.log", self.player)),
        )?;
        wait_for("the client to start", Duration::from_secs(60), || {
            self.pid()
        })?;
        let window = retry("the client's window", Duration::from_secs(60), || {
            parse::wine_window(&self.driver(&["find"])?).context("the driver didn't find it")
        })?;
        self.window = window.handle;
        self.wine_pid = window.pid;
        self.wait_for_character_screen(true)
    }

    /// Turns off Wine's separate Direct3D thread, only in the clone. It keeps more than
    /// half a processor core busy, even while it waits.
    fn quiet_rendering(&self) -> Result<()> {
        self.set_registry(r"HKCU\Software\Wine\Direct3D", "csmt", "REG_DWORD", "0")
    }

    fn set_registry(&self, key: &str, name: &str, kind: &str, value: &str) -> Result<()> {
        let value = ["/v", name, "/t", kind, "/d", value, "/f"];
        output(self.wine()?.args(["reg", "add", key]).args(value))
            .context("couldn't change Wine's settings")?;
        Ok(())
    }

    /// The client's process id outside Wine, while it's running.
    fn pid(&self) -> Result<Option<u32>> {
        // `ww` stops ps from cutting long command lines short.
        let ps = output(Command::new("ps").args(["-axww", "-o", "pid=,command="]))?;
        let mut pids = parse::client_pids(&ps, self.host, self.port, &self.player);
        if !LINUX {
            return Ok(pids.next());
        }
        // Another checkout can have this port by now, if our server is gone.
        let prefix = self.prefix()?;
        Ok(pids.find(|pid| {
            fs::read(format!("/proc/{pid}/environ"))
                .is_ok_and(|variables| parse::has_prefix(&variables, &prefix))
        }))
    }

    fn running_pid(&self) -> Result<u32> {
        self.pid()?.with_context(|| {
            let player = &self.player;
            format!("{player}'s client has closed. Run `cargo xtask client start --as {player}`")
        })
    }

    /// Ends everything in the client's Wine prefix, which is only ever a clone,
    /// and closes its display.
    fn stop(&self) -> Result<()> {
        let stopped = if is_clone(&self.prefix()?) {
            self.stop_wine()
        } else {
            Ok(())
        };
        if let Some(display) = &self.display {
            display.close()?;
        }
        stopped
    }

    fn stop_wine(&self) -> Result<()> {
        if let Err(error) = output(self.wine()?.args(["wineboot", "--kill"])) {
            // If Wine doesn't work at all, there's usually no client either.
            return match self.pid()? {
                Some(_) => Err(error),
                None => Ok(()),
            };
        }
        if LINUX {
            self.wait_for_wine();
        }
        wait_for("the client to stop", Duration::from_secs(10), || {
            Ok(self.pid()?.is_none().then_some(()))
        })
    }

    /// Waits for Wine's server, which ends a moment after the client and saves its
    /// settings then.
    fn wait_for_wine(&self) {
        // It's next to `wine`, or on the PATH too. If it can't tell us, or takes too
        // long, the settings are only saved later.
        let server = Path::new(&self.wine).with_file_name("wineserver");
        let mut command = Command::new(server);
        command.arg("-w").stdin(Stdio::null());
        command.stdout(Stdio::null()).stderr(Stdio::null());
        let Ok(prefix) = self.prefix() else { return };
        let Ok(mut waiting) = command.env("WINEPREFIX", prefix).spawn() else {
            return;
        };
        let ended = wait_for("Wine to stop", Duration::from_secs(10), || {
            Ok(waiting.try_wait()?)
        });
        if ended.is_err() {
            let _ = waiting.kill();
            let _ = waiting.wait();
        }
    }

    /// Keeps a program that uses Wine away from your own desktop on Linux.
    fn isolate<'a>(&self, command: &'a mut Command) -> &'a mut Command {
        if LINUX {
            command.env_remove("DISPLAY");
            // Without a name, Wayland programs would look for your desktop's.
            command.env("WAYLAND_DISPLAY", "gromnie-has-none");
            if let Some(gpu) = &self.gpu {
                command
                    .env("WINEDLLOVERRIDES", GPU_OVERRIDES)
                    .env("DXVK_FILTER_DEVICE_NAME", gpu)
                    .env("DXVK_FRAME_RATE", "30")
                    // Mesa copies each frame to the display, which has no card.
                    .env("MESA_VK_WSI_DEBUG", "sw");
            } else {
                command.env("WINEDLLOVERRIDES", OVERRIDES);
                // Drawing takes every core otherwise. This is 30 frames a second.
                if std::env::var_os("LP_NUM_THREADS").is_none() {
                    command.env("LP_NUM_THREADS", "4");
                }
            }
        }
        if let Some(display) = &self.display {
            command.env("DISPLAY", display.name());
        }
        command
    }

    /// Wine, in the client's own prefix.
    fn wine(&self) -> Result<Command> {
        let mut command = Command::new(&self.wine);
        command
            .env("WINEPREFIX", self.prefix()?)
            .env("WINEDEBUG", "-all");
        self.isolate(&mut command);
        Ok(command)
    }

    /// Runs the input driver inside the client's Wine prefix.
    fn driver(&self, args: &[&str]) -> Result<String> {
        output(self.wine()?.arg(&self.driver).args(args))
    }

    /// Sends an action to the client's own window.
    fn drive(&self, action: &[&str]) -> Result<String> {
        self.running_pid()?;
        let (window, pid) = (self.window.to_string(), self.wine_pid.to_string());
        self.driver(&[&[window.as_str(), pid.as_str()], action].concat())
    }

    fn window(&self) -> Result<WineWindow> {
        parse::wine_window(&self.drive(&["size"])?).context("couldn't read the window's size")
    }

    fn check_point(&self, x: u16, y: u16) -> Result<()> {
        let WineWindow { width, height, .. } = self.window()?;
        if u32::from(x) >= width || u32::from(y) >= height {
            bail!("{x},{y} is outside the client, which is {width}x{height}");
        }
        Ok(())
    }

    fn click(&self, x: u16, y: u16, right: bool, count: u32) -> Result<()> {
        self.check_point(x, y)?;
        let button = if right { "right" } else { "left" };
        let [x, y] = [x, y].map(|n| n.to_string());
        self.drive(&["click", &x, &y, button, &count.to_string()])?;
        Ok(())
    }

    fn drag(&self, from: (u16, u16), to: (u16, u16)) -> Result<()> {
        self.check_point(from.0, from.1)?;
        self.check_point(to.0, to.1)?;
        let [x1, y1, x2, y2] = [from.0, from.1, to.0, to.1].map(|n| n.to_string());
        self.drive(&["drag", &x1, &y1, &x2, &y2])?;
        Ok(())
    }

    fn type_text(&self, text: &str) -> Result<()> {
        parse::check_text(text)?;
        self.drive(&["type", text])?;
        Ok(())
    }

    fn key(&self, name: &str, hold_ms: u64) -> Result<()> {
        let code = parse::key_code(name)?.to_string();
        self.drive(&["key", &code, &hold_ms.to_string()])?;
        Ok(())
    }

    fn chat(&self, text: &str) -> Result<()> {
        parse::check_text(text)?;
        self.key("enter", 80)?;
        sleep(Duration::from_millis(300));
        self.type_text(text)?;
        sleep(Duration::from_millis(300));
        self.key("enter", 80)
    }

    /// Clicks through character creation, keeping the defaults.
    fn create_character(&self, name: &str) -> Result<()> {
        parse::check_text(name)?;
        self.require_character_screen()?;
        self.click(343, 241, false, 1)?; // Create Character
        self.wait_for_character_screen(false)?;
        self.click(703, 31, false, 1)?; // Summary
        sleep(Duration::from_secs(2));
        self.type_text(name)?;
        self.enter_world_at(717, 569) // Finish
    }

    fn enter_world(&self) -> Result<()> {
        self.require_character_screen()?;
        self.enter_world_at(343, 392) // Enter
    }

    fn require_character_screen(&self) -> Result<()> {
        if !picture::is_character_screen(&self.picture()?) {
            bail!("the client isn't at the character screen");
        }
        Ok(())
    }

    /// Clicks a button that leads into the world, and waits to get there.
    fn enter_world_at(&self, x: u16, y: u16) -> Result<()> {
        if Session::load()?.server_pid.is_none() {
            return self.enter_world_elsewhere(x, y);
        }
        let entering = format!("LOGIN_SEND_ENTER_WORLD received account={} ", self.player);
        let entered = count_in_log(&entering)?;
        let loading = format!("WORLD_LOADED account={} ", self.player);
        let loaded = count_in_log(&loading)?;
        self.click(x, y, false, 1)?;
        wait_for_log(&entering, entered + 1, Duration::from_secs(20))
            .context("couldn't enter the world. Take a screenshot to see why")?;
        // What's typed before that gets lost.
        wait_for_log(&loading, loaded + 1, Duration::from_secs(120))
            .context("the world didn't load. Take a screenshot to see why")?;
        println!("In the world.");
        Ok(())
    }

    /// The same without the server's log.
    fn enter_world_elsewhere(&self, x: u16, y: u16) -> Result<()> {
        self.click(x, y, false, 1)?;
        let mut since = None;
        wait_for("the world", Duration::from_secs(120), || {
            self.running_pid()?;
            // The picture can fail while the window changes its size.
            if !self.picture().is_ok_and(|it| picture::is_world(&it)) {
                since = None;
                return Ok(None);
            }
            // It looks the same for a moment before the tunnel. What's typed before the world
            // is there gets lost.
            let since = *since.get_or_insert_with(Instant::now);
            Ok((since.elapsed() >= Duration::from_secs(3)).then_some(()))
        })
        .context("couldn't enter the world. Take a screenshot to see why")?;
        println!("In the world.");
        Ok(())
    }

    fn screenshot(&self, path: &Path) -> Result<()> {
        save_png(&self.picture()?, path)?;
        println!("{}", path.display());
        Ok(())
    }

    /// Captures the game, without its title bar.
    fn picture(&self) -> Result<RgbaImage> {
        let pid = self.running_pid()?;
        if let Some(display) = &self.display {
            return display.capture();
        }
        let height = self.window()?.height;
        let found = output(Command::new("osascript").args([
            "-l",
            "JavaScript",
            "-e",
            FIND_MAC_WINDOW,
            &pid.to_string(),
        ]))?;
        let window = parse::mac_window(&found)
            .context("the client has no window on screen. Is it minimised?")?;
        let path = dir()?.join(format!("{}-capture.png", self.player));
        output(
            Command::new("screencapture")
                .args(["-x", "-o", &format!("-l{}", window.id)])
                .arg(&path),
        )
        .context("couldn't capture the screen. Allow Screen Recording in System Settings")?;
        picture::client_area(&image::open(&path)?.into_rgba8(), &window, height)
    }

    fn wait_for_character_screen(&self, showing: bool) -> Result<()> {
        let what = if showing {
            "the character screen"
        } else {
            "the character screen to close"
        };
        let mut last = None;
        let shown = wait_for(what, Duration::from_secs(60), || {
            self.running_pid()?;
            match self.picture() {
                Ok(picture) => {
                    last = None;
                    Ok((picture::is_character_screen(&picture) == showing).then_some(()))
                }
                // Its window isn't there yet, or is changing.
                Err(error) if self.display.is_some() => {
                    last = Some(error);
                    Ok(None)
                }
                Err(error) => Err(error),
            }
        });
        match (shown, last) {
            (Err(error), Some(last)) => return Err(last.context(error)),
            (shown, _) => shown?,
        }
        // It takes clicks a moment after it's drawn.
        sleep(Duration::from_secs(1));
        Ok(())
    }
}

/// Replaces whatever is at `prefix` with a clone of `source`. Clones on Linux share
/// the large files in the `shared` folder.
#[cfg_attr(not(unix), allow(unused_variables))]
fn clone_prefix(source: &Path, prefix: &Path, shared: &Path) -> Result<()> {
    // `cp` would only copy the link if it's one.
    let source = fs::canonicalize(source)?;
    if prefix.is_symlink() {
        fs::remove_file(prefix)?;
    } else if prefix.exists() {
        fs::remove_dir_all(prefix)?;
    }
    if LINUX {
        #[cfg(unix)]
        shared::SharedFiles::open(shared)?
            .clone_prefix(&source, prefix)
            .context("couldn't clone the Wine prefix")?;
    } else {
        // `-c` shares the files' disk space until one side changes them.
        output(Command::new("cp").arg("-cRp").arg(&source).arg(prefix))
            .context("couldn't clone the Wine prefix")?;
    }
    // Clones on macOS keep such links on purpose, as they always have: nobody has
    // tried this there yet.
    if LINUX {
        fs::canonicalize(prefix)
            .map_err(Into::into)
            .and_then(|prefix| separate(&prefix, &prefix, &source))
            .context("couldn't separate the clone from your own files")?;
    }
    Ok(())
}

/// Changes links in a folder of the clone that lead to your own prefix, which tools
/// such as Lutris make, to lead to the clone. Wine also links folders such as
/// Documents, where the game saves its settings, to yours. Those are replaced with
/// copies, but with only the game's own files.
fn separate(folder: &Path, prefix: &Path, source: &Path) -> Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            separate(&path, prefix, source)?;
        }
        if !path.is_symlink() {
            continue;
        }
        // Nothing if it leads nowhere.
        let Ok(target) = fs::canonicalize(&path) else {
            continue;
        };
        if target.starts_with(prefix) {
            continue;
        }
        if let Ok(inside) = target.strip_prefix(source) {
            fs::remove_file(&path)?;
            let own = prefix.join(inside);
            output(Command::new("ln").arg("-s").arg(own).arg(&path))?;
        } else if path.starts_with(prefix.join("drive_c/users")) {
            fs::remove_file(&path)?;
            if target.is_file() {
                fs::copy(&target, &path)?;
            } else if target.is_dir() {
                fs::create_dir(&path)?;
                let settings = target.join("Asheron's Call");
                if settings.is_dir() {
                    output(Command::new("cp").arg("-RL").arg(settings).arg(&path))?;
                }
            }
        }
    }
    Ok(())
}

/// Whether there's a clone. Older versions could leave a link to your own prefix
/// there instead, in which nothing may be stopped.
fn is_clone(prefix: &Path) -> bool {
    prefix.is_dir() && !prefix.is_symlink()
}

/// The folder that a process runs in, on Linux.
fn process_folder(pid: u32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

/// Whether a process is still the program that we started.
fn is_running(pid: u32, program: &str) -> Result<bool> {
    let ps = Command::new("ps")
        .args(["-ww", "-o", "stat=,command=", "-p", &pid.to_string()])
        .output()?;
    let ps = String::from_utf8_lossy(&ps.stdout);
    // One that has ended is still listed, as a zombie, until its parent does too.
    Ok(ps.contains(program) && !ps.starts_with('Z'))
}

/// Ends a program that we started, if it's still running.
fn end(pid: u32, program: &str) -> Result<()> {
    if !is_running(pid, program)? {
        return Ok(());
    }
    // Some shells and agents block the first signal in all that they start.
    for signal in ["-TERM", "-KILL"] {
        // It can end by itself just before this.
        let _ = output(Command::new("kill").args([signal, &pid.to_string()]));
        let ended = wait_for("it to end", Duration::from_secs(3), || {
            Ok((!is_running(pid, program)?).then_some(()))
        });
        if ended.is_ok() {
            return Ok(());
        }
    }
    bail!("{program} (process {pid}) doesn't stop")
}

fn save_png(picture: &RgbaImage, path: &Path) -> Result<()> {
    // Otherwise, the format depends on the name.
    Ok(picture.save_with_format(path, image::ImageFormat::Png)?)
}

/// Builds a program. Returns where it is, which `CARGO_TARGET_DIR` and cargo's
/// settings can change.
fn build(args: &[&str]) -> Result<PathBuf> {
    let output = Command::new(crate::cargo_bin()?)
        .args(["build", "--message-format", "json-render-diagnostics"])
        .args(args)
        .current_dir(crate::project_root()?)
        .stderr(Stdio::inherit())
        .output()?;
    if !output.status.success() {
        bail!("cargo build {} failed", args.join(" "));
    }
    parse::executable(&String::from_utf8_lossy(&output.stdout))
        .with_context(|| format!("cargo build {} made no program", args.join(" ")))
}

/// Starts a program that keeps running after this one exits.
fn spawn(command: &mut Command, log: &Path) -> Result<Child> {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    let log = File::create(log)?;
    command
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .spawn()
        .with_context(|| format!("couldn't start {:?}", command.get_program()))
}

fn output(command: &mut Command) -> Result<String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = command
        .output()
        .with_context(|| format!("couldn't run {program}"))?;
    if !output.status.success() {
        bail!(
            "{program}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn wait_for<T>(
    what: &str,
    timeout: Duration,
    mut check: impl FnMut() -> Result<Option<T>>,
) -> Result<T> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(found) = check()? {
            return Ok(found);
        }
        if Instant::now() >= deadline {
            bail!("gave up waiting for {what}");
        }
        sleep(Duration::from_millis(250));
    }
}

/// Tries until it works. Otherwise, the error says why it didn't the last time.
fn retry<T>(what: &str, timeout: Duration, mut attempt: impl FnMut() -> Result<T>) -> Result<T> {
    let mut last = None;
    let found = wait_for(what, timeout, || {
        Ok(attempt().map_err(|error| last = Some(error)).ok())
    });
    match (found, last) {
        (Err(error), Some(last)) => Err(last.context(error)),
        (found, _) => found,
    }
}

fn count_in_log(text: &str) -> Result<usize> {
    Ok(fs::read_to_string(server_log()?)?.matches(text).count())
}

fn wait_for_log(text: &str, times: usize, timeout: Duration) -> Result<()> {
    wait_for(&format!("the server to log {text:?}"), timeout, || {
        Ok((count_in_log(text)? >= times).then_some(()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let name = format!("gromnie-xtask-{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Otherwise, a later `start` would join that server again without being asked to.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_server_elsewhere_is_forgotten_without_clients() {
        let host = Ipv4Addr::new(192, 0, 2, 1);
        let closed = Client {
            player: "ann".to_owned(),
            host,
            port: 1,
            wine: WINE.to_owned(),
            driver: PathBuf::new(),
            window: 0,
            wine_pid: 0,
            display: None,
            gpu: None,
        };
        let mut session = Session {
            server_pid: None,
            host,
            port: 1,
            wine: WINE.to_owned(),
            clients: BTreeMap::new(),
        };
        assert!(!session.server_running().unwrap());
        session.clients.insert("ann".to_owned(), closed);
        assert!(!session.server_running().unwrap());
    }

    /// If it was only another link to it, the harness would run in your own
    /// prefix, and `stop` would end your client.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_linked_prefix_is_cloned_and_not_linked() {
        use std::os::unix::fs::symlink;

        let dir = temp_dir("prefixes");
        let [own, link, clone] = ["own", "link", "clone"].map(|name| dir.join(name));
        fs::create_dir_all(own.join("dosdevices")).unwrap();
        fs::create_dir(own.join("drive_c")).unwrap();
        fs::write(own.join("system.reg"), "own").unwrap();
        symlink("../drive_c", own.join("dosdevices/c:")).unwrap();
        symlink(&own, &link).unwrap();
        // As older versions left it.
        symlink(&own, &clone).unwrap();
        assert!(!is_clone(&clone));

        // Again over a clone, as every start does.
        for _ in 0..2 {
            clone_prefix(&link, &clone, &dir.join("shared")).unwrap();
            assert!(is_clone(&clone));
            assert!(clone.join("dosdevices/c:").is_symlink());
            fs::write(clone.join("system.reg"), "changed").unwrap();
            assert_eq!(fs::read_to_string(own.join("system.reg")).unwrap(), "own");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    /// The game writes its settings there.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_clone_does_not_use_your_own_documents() {
        use std::os::unix::fs::symlink;

        let dir = temp_dir("documents");
        let [own, clone, home] = ["own", "clone", "home"].map(|name| dir.join(name));
        let [user, cloned] = [&own, &clone].map(|prefix| prefix.join("drive_c/users/me"));
        fs::create_dir_all(&user).unwrap();
        fs::create_dir_all(home.join("Asheron's Call")).unwrap();
        let settings = "Asheron's Call/UserPreferences.ini";
        fs::write(home.join(settings), "own").unwrap();
        fs::write(home.join("private"), "").unwrap();
        symlink(&home, user.join("Documents")).unwrap();
        symlink(home.join(settings), user.join("linked.ini")).unwrap();
        symlink(&user, own.join("drive_c/users/steamuser")).unwrap();
        fs::create_dir(own.join("dosdevices")).unwrap();
        symlink(own.join("drive_c"), own.join("dosdevices/c:")).unwrap();
        symlink("/", own.join("dosdevices/z:")).unwrap();

        clone_prefix(&own, &clone, &dir.join("shared")).unwrap();
        assert_eq!(
            fs::read_link(clone.join("dosdevices/z:")).unwrap(),
            Path::new("/")
        );
        let documents = clone.join("dosdevices/c:/users/steamuser/Documents");
        assert!(!documents.join("private").exists());
        assert_eq!(fs::read_to_string(documents.join(settings)).unwrap(), "own");
        fs::write(documents.join(settings), "changed").unwrap();
        assert_eq!(
            fs::read_to_string(cloned.join("Documents").join(settings)).unwrap(),
            "changed"
        );
        let linked = cloned.join("linked.ini");
        assert_eq!(fs::read_to_string(&linked).unwrap(), "own");
        fs::write(linked, "changed").unwrap();
        assert_eq!(fs::read_to_string(home.join(settings)).unwrap(), "own");
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_ignores_being_asked_is_ended_too() {
        let mut stubborn = Command::new("sh")
            .args(["-c", "trap '' TERM; echo; while :; do sleep 1; done"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // It only ignores the signal from here on.
        let mut ready = [0];
        std::io::Read::read_exact(stubborn.stdout.as_mut().unwrap(), &mut ready).unwrap();
        // Another program that got its number is left alone.
        end(stubborn.id(), "gromnie-server").unwrap();
        assert!(stubborn.try_wait().unwrap().is_none());
        end(stubborn.id(), "trap").unwrap();
        assert!(stubborn.try_wait().unwrap().is_some());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn wine_never_gets_your_own_desktop() {
        let client = Client {
            player: "ann".into(),
            host: HOST,
            port: 9100,
            wine: "wine".into(),
            driver: PathBuf::new(),
            window: 0,
            wine_pid: 0,
            display: None,
            gpu: None,
        };
        let command = client.wine().unwrap();
        let variable = |name: &str| command.get_envs().find(|(key, _)| *key == name);
        assert_eq!(variable("DISPLAY").unwrap().1, None);
        // If it was only removed, Wayland would use wayland-0.
        assert!(variable("WAYLAND_DISPLAY").unwrap().1.is_some());
    }

    #[test]
    fn a_server_gets_two_free_ports() {
        // Any port that has some after it, to not depend on what else is running.
        let (first, _taken) = (20_000..30_000)
            .step_by(2)
            .find_map(|first| {
                check_ports(first).ok()?;
                // The second one of the pair is enough.
                let taken = UdpSocket::bind((HOST, first + 1)).ok()?;
                Some((first, taken))
            })
            .unwrap();
        let port = choose_port(None, first).unwrap();
        assert!(port > first + 1);
        assert_eq!((port - first) % 2, 0);
        let error = choose_port(Some(first), first).unwrap_err();
        assert!(error.to_string().contains("is taken"), "{error}");
    }

    #[test]
    fn giving_up_says_why() {
        let mut errors = ["no driver", "no window"].into_iter();
        let result = retry("it", Duration::from_millis(100), || {
            errors.next().map_or(Ok(()), |error| bail!(error))
        });
        // The second attempt is the last one.
        assert_eq!(
            format!("{:#}", result.unwrap_err()),
            "gave up waiting for it: no window"
        );
        assert!(retry("it", Duration::ZERO, || Ok(())).is_ok());
    }

    #[test]
    fn a_screenshot_is_a_png_whatever_its_name() {
        let dir = temp_dir("screenshots");
        let picture = RgbaImage::new(2, 1);
        for name in ["shot.png", "shot", "shot.jpg"] {
            let path = dir.join(name);
            save_png(&picture, &path).unwrap();
            let bytes = fs::read(&path).unwrap();
            let format = image::guess_format(&bytes).unwrap();
            assert_eq!(format, image::ImageFormat::Png, "{name}");
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
