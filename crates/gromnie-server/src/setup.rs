//! Asks the operator what `gromnie-server run` has to know, and lists the server on a site if
//! they want that.

use std::io::{BufRead, ErrorKind, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::time::Duration;

use clap::builder::BoolishValueParser;
use gromnie_server_core::links::check_did;
use gromnie_server_core::tickets::TicketChecker;
use gromnie_server_sheets::{Key, Registration, SERVERS_PATH};
use serde::Deserialize;
use tokio::net::UdpSocket;

use crate::config::{Config, Listing};
use crate::{KEY_FILE, now_secs, publisher, write_key};

const SITE: &str = "https://zefir.treestats.net";
const PORT: u16 = 9000;
/// The site first asks the server if it's there, for up to 10 seconds.
const PATIENCE: Duration = Duration::from_secs(60);

/// It asks for what isn't given here. If nobody can answer, it takes what's in brackets, or what
/// was chosen the last time.
#[derive(clap::Args, Default)]
pub struct SetupArgs {
    /// Whether to list the server on the site [yes]
    #[arg(long, value_name = "YES_OR_NO", value_parser = BoolishValueParser::new())]
    list: Option<bool>,
    /// What players call the server
    #[arg(long)]
    name: Option<String>,
    /// Where players find it, such as play.example.org or 203.0.113.5:9000. The port stays as
    /// it was if it isn't in there, or is 9000
    #[arg(long, value_name = "HOST[:PORT]")]
    address: Option<String>,
    /// Whether the site shows how many accounts there are [yes]
    #[arg(long, value_name = "YES_OR_NO", value_parser = BoolishValueParser::new())]
    count_accounts: Option<bool>,
    /// Whether players can also log in with a password [yes]
    #[arg(long, value_name = "YES_OR_NO", value_parser = BoolishValueParser::new())]
    passwords: Option<bool>,
    /// The UDP port, for a server that isn't listed [9000]
    #[arg(long, conflicts_with = "address")]
    port: Option<u16>,
    /// Which of this computer's addresses to listen on [0.0.0.0, which is all of them]
    #[arg(long, value_name = "IP")]
    listen: Option<IpAddr>,
    /// Whether to forget all accounts and characters whenever the server stops [no]. The site
    /// then deletes the records of those characters
    #[arg(long, value_name = "YES_OR_NO", value_parser = BoolishValueParser::new())]
    in_memory: Option<bool>,
    /// The site that lists the server [https://zefir.treestats.net]
    #[arg(long, value_name = "URL")]
    site: Option<String>,
}

/// Asks questions.
pub struct Asker<'a> {
    /// Nothing if nobody can answer.
    pub input: Option<&'a mut dyn BufRead>,
    pub output: &'a mut dyn Write,
}

impl Asker<'_> {
    fn say(&mut self, text: &str) -> Result<(), String> {
        let said = writeln!(self.output, "{text}").and_then(|()| self.output.flush());
        said.map_err(|err| err.to_string())
    }

    /// Ask until `parse` takes the answer. `flag` is how to answer beforehand.
    fn ask<T>(
        &mut self,
        question: &str,
        flag: &str,
        default: Option<&str>,
        parse: impl Fn(&str) -> Result<T, String>,
    ) -> Result<T, String> {
        let Some(input) = &mut self.input else {
            let default = default.ok_or_else(|| format!("{flag} is missing"))?;
            return parse(default);
        };
        loop {
            let shown = default.map_or(String::new(), |it| format!(" [{it}]"));
            let mut line = String::new();
            let read = write!(self.output, "{question}{shown}: ")
                .and_then(|()| self.output.flush())
                .and_then(|()| input.read_line(&mut line));
            if read.map_err(|err| err.to_string())? == 0 {
                return Err("nothing was changed".into());
            }
            let answer = match (line.trim(), default) {
                ("", Some(default)) => default,
                ("", None) => continue,
                (answer, _) => answer,
            };
            match parse(answer) {
                Ok(parsed) => return Ok(parsed),
                Err(why) => writeln!(self.output, "{why}").map_err(|err| err.to_string())?,
            }
        }
    }

    fn yes(
        &mut self,
        question: &str,
        flag: &str,
        given: Option<bool>,
        default: bool,
    ) -> Result<bool, String> {
        if let Some(given) = given {
            return Ok(given);
        }
        let default = if default { "yes" } else { "no" };
        self.ask(question, flag, Some(default), |answer| {
            match &*answer.to_lowercase() {
                "y" | "yes" => Ok(true),
                "n" | "no" => Ok(false),
                _ => Err("Please answer yes or no.".into()),
            }
        })
    }
}

fn parse_port(port: &str) -> Result<u16, String> {
    let port = port.parse().ok().filter(|it| (1..u16::MAX).contains(it));
    port.ok_or_else(|| "The port has to be between 1 and 65534.".into())
}

/// The site checks the host. Without a port in there, it's `port`.
fn parse_address(address: &str, port: u16) -> Result<(String, u16), String> {
    let (host, port) = match address.split_once(':') {
        Some((host, port)) => (host, parse_port(port)?),
        None => (address, port),
    };
    if host.is_empty() || host.contains(|c: char| c.is_whitespace() || "/:@".contains(c)) {
        return Err("That's no address. It's like play.example.org or 203.0.113.5:9000.".into());
    }
    Ok((host.into(), port))
}

fn parse_url(url: &str) -> Result<String, String> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err("That's no site. It's like https://zefir.treestats.net.".into());
    }
    Ok(url.trim_end_matches('/').to_owned())
}

/// What the operator wants. The site hasn't heard of it yet, so there can be no DID and key.
/// `ask_all` also asks for what's nearly always right.
fn choose(
    args: SetupArgs,
    old: Option<&Config>,
    ask_all: bool,
    asker: &mut Asker,
) -> Result<Config, String> {
    let listing = old.and_then(|it| it.site.as_ref());
    let url = args.site.as_deref();
    let url = url.or(listing.map(|it| &*it.url)).unwrap_or(SITE);
    let mut url = parse_url(url)?;
    let listen = args.listen.or(old.map(|it| it.listen));
    let mut listen = listen.unwrap_or(Ipv4Addr::UNSPECIFIED.into());
    let in_memory = args.in_memory.or(old.map(|it| it.in_memory));
    let in_memory = in_memory.unwrap_or(false);
    if ask_all {
        url = asker.ask("Site that lists servers", "--site", Some(&url), parse_url)?;
        let question = "Address of this computer to listen on, 0.0.0.0 for all";
        let parse = |it: &str| it.parse().map_err(|_| "That's no IP address.".to_owned());
        listen = asker.ask(question, "--listen", Some(&listen.to_string()), parse)?;
    }
    let old_port = old.map_or(PORT, |it| it.port);

    // Whoever has a server that isn't listed chose that.
    let is_listed = old.is_none_or(|it| it.site.is_some());
    if args.list.is_none() {
        asker.say(&format!(
            "{url} can list your server for everyone. Players can then log in with an AT Protocol \
             identity, such as a Bluesky account, and the site publishes the character sheets of \
             those who allow it there."
        ))?;
    }
    if !asker.yes("List it?", "--list", args.list, is_listed)? {
        let useless = [
            ("--name", args.name.is_some()),
            ("--address", args.address.is_some()),
            ("--count-accounts", args.count_accounts.is_some()),
            ("--passwords", args.passwords.is_some()),
        ];
        if let Some((flag, _)) = useless.iter().find(|(_, given)| *given) {
            return Err(format!("{flag} is only for servers that are listed"));
        }
        let port = match args.port {
            Some(port) => parse_port(&port.to_string())?,
            None => asker.ask(
                "UDP port",
                "--port",
                Some(&old_port.to_string()),
                parse_port,
            )?,
        };
        return Ok(Config {
            listen,
            port,
            in_memory,
            site: None,
        });
    }
    if args.port.is_some() {
        return Err("--port is for servers that aren't listed. Add it to --address instead".into());
    }

    let name = match args.name {
        Some(name) => name,
        None => {
            let old = listing.map(|it| &*it.name);
            asker.ask("Name of the server", "--name", old, |it| Ok(it.to_owned()))?
        }
    };
    let (host, port) = match args.address {
        Some(address) => parse_address(&address, old_port)?,
        None => {
            let old = listing.map(|it| format!("{}:{old_port}", it.host));
            let question = "Its public address, such as play.example.org or 203.0.113.5:9000";
            let parse = |it: &str| parse_address(it, old_port);
            asker.ask(question, "--address", old.as_deref(), parse)?
        }
    };
    let count_accounts = asker.yes(
        "Show how many accounts it has?",
        "--count-accounts",
        args.count_accounts,
        listing.is_none_or(|it| it.count_accounts),
    )?;
    let passwords = asker.yes(
        "Can players also log in with a password? Then anyone can make an account.",
        "--passwords",
        args.passwords,
        listing.is_none_or(|it| it.passwords),
    )?;
    Ok(Config {
        listen,
        port,
        in_memory,
        site: Some(Listing {
            url,
            name,
            host,
            did: String::new(),
            ticket_key: String::new(),
            passwords,
            count_accounts,
        }),
    })
}

/// What the site says about a server that it listed.
#[derive(Deserialize)]
struct Listed {
    did: String,
    ticket_key: String,
    page: String,
}

/// Show whoever asks at this socket that the server with `key` is here. Never ends.
async fn answer_challenges(socket: &UdpSocket, key: &Key) {
    let mut buffer = [0; 1024];
    loop {
        // Some systems fail here if an earlier answer didn't arrive.
        let Ok((length, from)) = socket.recv_from(&mut buffer).await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        if let Some(answer) = key.answer(&buffer[..length]) {
            let _ = socket.send_to(&answer, from).await;
        }
    }
}

/// Send `registration` to the site. Fails with what it said.
async fn register(url: &str, registration: Registration, key: &Key) -> Result<Listed, String> {
    let signed = registration.sign(key).map_err(|err| err.to_string())?;
    let request = publisher::client(PATIENCE)?.post(format!("{url}{SERVERS_PATH}"));
    let answer = request.json(&signed).send().await;
    let answer = answer.map_err(|err| format!("couldn't reach {url}: {err}"))?;
    let status = answer.status();
    let body = answer.text().await.map_err(|err| err.to_string())?;
    if !status.is_success() {
        let said: Option<serde_json::Value> = serde_json::from_str(&body).ok();
        let why = said.as_ref().and_then(|it| it["error"].as_str());
        let why = why.map_or(status.to_string(), str::to_owned);
        return Err(format!("{url} didn't list your server: {why}"));
    }
    let listed = serde_json::from_str(&body);
    let listed: Listed = listed.map_err(|err| format!("{url} said something odd: {err}"))?;
    check_did(&listed.did)?;
    TicketChecker::new(&listed.did, [&listed.ticket_key])?;
    Ok(listed)
}

/// List a server that will listen there. `was_there` is whether the site already knows it at
/// that address.
async fn list(
    listing: &Listing,
    listen: IpAddr,
    port: u16,
    was_there: bool,
    key: &Key,
    asker: &mut Asker<'_>,
) -> Result<Listed, String> {
    let registration = Registration {
        site: listing.url.clone(),
        name: listing.name.clone(),
        host: listing.host.clone(),
        port,
        snapshot: now_secs() as u64,
    };
    let answer = register(&listing.url, registration, key);
    match UdpSocket::bind((listen, port)).await {
        Ok(socket) => {
            asker.say(&format!(
                "{} now asks your server at {}:{port} if it's there...",
                listing.url, listing.host
            ))?;
            tokio::select! {
                listed = answer => listed,
                () = answer_challenges(&socket, key) => unreachable!("it never ends"),
            }
        }
        // The site doesn't ask again, so the server can keep running.
        Err(err) if err.kind() == ErrorKind::AddrInUse && was_there => {
            answer.await.map_err(|why| {
                format!(
                    "{why}
If the site has to ask your server again, stop it first: something is \
                     using UDP port {port}"
                )
            })
        }
        Err(err) if err.kind() == ErrorKind::AddrInUse => Err(format!(
            "Something is using UDP port {port}. If that's your server, stop it first"
        )),
        Err(err) => Err(format!(
            "couldn't listen on {listen}, UDP port {port}: {err}"
        )),
    }
}

/// Returns what to tell the operator.
pub async fn setup(dir: &Path, args: SetupArgs, asker: &mut Asker<'_>) -> Result<String, String> {
    let old = Config::load(dir)?;
    let mut config = choose(args, old.as_ref(), false, asker)?;
    std::fs::create_dir_all(dir).map_err(|err| format!("couldn't make {dir:?}: {err}"))?;
    let old_listing = old.as_ref().and_then(|it| it.site.as_ref());
    let path = dir.join(KEY_FILE);
    let page = loop {
        let Config { listen, port, .. } = config;
        let Some(listing) = &mut config.site else {
            break None;
        };
        // Before the site hears of it, or the server could be listed with a key that's lost.
        if !path.exists() {
            write_key(&path, &Key::generate()?.secret())?;
        }
        let key = publisher::read_key(&path)?;
        let was_there = old.as_ref().is_some_and(|it| it.port == port)
            && old_listing.is_some_and(|it| it.url == listing.url && it.host == listing.host);
        match list(listing, listen, port, was_there, &key, asker).await {
            Ok(listed) => {
                listing.did = listed.did;
                listing.ticket_key = listed.ticket_key;
                break Some(listed.page);
            }
            Err(why) if asker.input.is_none() => return Err(why),
            Err(why) => asker.say(&format!(
                "\n{why}\n\nChange what's wrong, and press Enter for the rest. If nothing is, \
                 that tries it again."
            ))?,
        }
        config = choose(SetupArgs::default(), Some(&config), true, asker)?;
    };
    config.save(dir)?;

    let port = config.port;
    let ports = format!("Players need UDP ports {port} and {}.", port + 1);
    let mut done = String::new();
    if let (Some(page), Some(listing)) = (page, &config.site) {
        done = format!(
            "Your server is listed: {page}\nWhat identifies it, whatever its name is: {}\n\
             Keep a copy of {}, and show it to nobody: whoever has it can pass for your server, \
             and without it, you have to register as a new one.\n",
            listing.did,
            path.display(),
        );
    }
    done += "Start your server with `gromnie-server run`, or again if it's running. ";
    done += &ports;
    let url = config.site.as_ref().map(|it| &it.url);
    if let Some(old) = old_listing.filter(|it| Some(&it.url) != url) {
        done += &format!(
            "\n{} still lists it. Ask its operator to remove it.",
            old.url
        );
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns what was chosen, and what it asked.
    fn answer(answers: &str, old: Option<&Config>) -> (Result<Config, String>, String) {
        let (mut input, mut output) = (answers.as_bytes(), Vec::new());
        let mut asker = Asker {
            input: Some(&mut input),
            output: &mut output,
        };
        let chosen = choose(SetupArgs::default(), old, false, &mut asker);
        (chosen, String::from_utf8(output).unwrap())
    }

    #[test]
    fn it_asks_again_until_an_answer_makes_sense() {
        let answers = "\n\nDereth\na b\nplay.example.org:99999\nplay.example.org\nmaybe\nN\n\n";
        let (chosen, asked) = answer(answers, None);
        let chosen = chosen.unwrap();
        assert_eq!(
            (chosen.port, &*chosen.listen.to_string()),
            (9000, "0.0.0.0")
        );
        let site = chosen.site.unwrap();
        assert_eq!((&*site.name, &*site.host), ("Dereth", "play.example.org"));
        assert_eq!((site.count_accounts, site.passwords), (false, true));
        assert_eq!(site.url, SITE);
        assert_eq!(asked.matches("no address").count(), 1, "{asked}");
        assert_eq!(asked.matches("between 1 and 65534").count(), 1, "{asked}");
        assert_eq!(asked.matches("yes or no").count(), 1, "{asked}");
    }

    #[test]
    fn it_suggests_what_was_chosen_before() {
        let answers = "yes\nDereth\n203.0.113.5:9010\nno\nno\n";
        let first = answer(answers, None).0.unwrap();
        assert_eq!(first.port, 9010);
        assert_eq!(answer("\n\n\n\n\n", Some(&first)).0.unwrap(), first);
        let moved = answer("\n\nnew.example.org\n\n\n", Some(&first)).0.unwrap();
        assert_eq!(
            (moved.port, &*moved.site.unwrap().host),
            (9010, "new.example.org")
        );
        let unlisted = answer("no\n\n", Some(&first)).0.unwrap();
        assert_eq!((unlisted.port, &unlisted.site), (9010, &None));
        assert_eq!(answer("\n\n", Some(&unlisted)).0.unwrap(), unlisted);
    }

    /// With a site that can't be reached.
    #[tokio::test]
    async fn the_answers_can_be_corrected_if_it_does_not_work() {
        let dir = std::env::temp_dir().join(format!("gromnie-setup-{}", std::process::id()));
        let old = Config {
            listen: Ipv4Addr::LOCALHOST.into(),
            port: 9000,
            in_memory: true,
            site: None,
        };
        std::fs::create_dir_all(&dir).unwrap();
        old.save(&dir).unwrap();
        let (mut input, mut output) = (
            &b"\n\n\n127.0.0.2\n\n\n\n\n\n\n127.0.0.1\nno\n9010\n"[..],
            Vec::new(),
        );
        let mut asker = Asker {
            input: Some(&mut input),
            output: &mut output,
        };
        let args = SetupArgs {
            list: Some(true),
            name: Some("Dereth".into()),
            address: Some("play.example.org".into()),
            site: Some("http://127.0.0.1:1".into()),
            ..SetupArgs::default()
        };
        let done = setup(&dir, args, &mut asker).await.unwrap();
        let config = Config::load(&dir).unwrap().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("Name of the server [Dereth]"), "{output}");
        assert!(output.contains("[play.example.org:9000]"), "{output}");
        assert!(output.contains("0.0.0.0 for all [127.0.0.2]"), "{output}");
        assert_eq!(config.listen, Ipv4Addr::LOCALHOST);
        assert_eq!((config.port, config.site), (9010, None), "{done}");
        assert!(config.in_memory);
    }

    #[test]
    fn it_stops_if_nobody_answers() {
        assert!(answer("yes\nDereth\n", None).0.is_err());
        let mut asker = Asker {
            input: None,
            output: &mut Vec::new(),
        };
        let args = SetupArgs::default();
        let why = choose(args, None, false, &mut asker).unwrap_err();
        assert!(why.contains("--name"), "{why}");
    }
}
