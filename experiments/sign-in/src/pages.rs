//! The few pages that there are.

use std::collections::HashMap;

use gromnie_server_core::{
    sheets::{Sheet, Value},
    skills::Advancement,
};
use url::Url;

use crate::{
    characters::{Character, Hidden, Place, Player},
    logins::{CODE_TIME, Request},
    servers::Server,
};

/// For text and for attributes in double quotes.
fn escape(text: &str) -> String {
    let mut escaped = String::new();
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            c => escaped.push(c),
        }
    }
    escaped
}

/// `body` is HTML.
fn page(title: &str, body: &str) -> String {
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
<style>
:root {{ color-scheme: light dark; }}
body {{ font: 1rem/1.5 system-ui, sans-serif; max-width: 34rem; margin: 3rem auto; padding: 0 1rem; }}
h1 {{ font-size: 1.5rem; }}
label {{ display: block; font-weight: 600; }}
input, button {{ font: inherit; padding: .5rem .75rem; box-sizing: border-box; }}
select {{ font: inherit; }}
input {{ width: 100%; margin: .25rem 0 1rem; }}
input[type=checkbox] {{ width: auto; margin: 0 .5rem 0 0; }}
label.box {{ font-weight: 400; margin: 0 0 1rem; }}
output {{ display: block; font: 700 2rem/1.5 ui-monospace, monospace; letter-spacing: .1em; }}
code {{ overflow-wrap: anywhere; }}
table {{ border-collapse: collapse; width: 100%; }}
td {{ padding: .25rem 0; border-bottom: 1px solid #8884; }}
th {{ text-align: left; }}
td + td, th + th {{ text-align: right; }}
.card {{ border: 1px solid #8884; border-radius: .5rem; padding: 0 1rem; }}
.card form {{ display: flex; align-items: center; justify-content: space-between; margin: 1rem 0; }}
.button {{ display: inline-block; padding: .5rem .75rem; border: 1px solid; border-radius: .25rem; text-decoration: none; }}
.error {{ border-left: .25rem solid #c33; padding-left: .75rem; }}
</style>
</head>
<body>
<h1>{title}</h1>
{body}
</body>
</html>
"#
    )
}

pub fn error(text: &str) -> String {
    let text = escape(text);
    page("That didn't work", &format!("<p>{text}</p>"))
}

/// For someone who didn't come from a launcher.
pub fn not_signed_in() -> String {
    let body = "<p>You weren't signed in. <a href=\"/sign-in\">Try again</a></p>";
    page("That didn't work", body)
}

/// For a launcher on another computer.
pub fn code(code: &str) -> String {
    let (code, minutes) = (escape(code), CODE_TIME.as_secs() / 60);
    let body = format!(
        "<p>Type this code into the terminal where you started this:</p>\n\
         <output>{code}</output>\n\
         <p>It works once, within {minutes} minutes. Don't give it to anyone: they could \
         play as you.</p>"
    );
    page("You're signed in", &body)
}

/// Such as "1 account".
fn count(number: u64, one: &str) -> String {
    let more = if number == 1 { "" } else { "s" };
    format!("{number} {one}{more}")
}

/// What's known about a server.
pub struct Numbers {
    /// `None` if it doesn't tell.
    pub accounts: Option<u64>,
    /// Only public ones.
    pub characters: u32,
    /// The day of its last report.
    pub heard: Option<String>,
}

impl std::fmt::Display for Numbers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(accounts) = self.accounts {
            write!(f, "{}, ", count(accounts, "account"))?;
        }
        f.write_str(&count(self.characters.into(), "public character"))
    }
}

/// The path of a page below `/servers`, with these parts.
fn path(parts: &[&str]) -> String {
    let mut url = Url::parse("https://site/servers").expect("it's a URL");
    if let Ok(mut path) = url.path_segments_mut() {
        path.extend(parts);
    }
    escape(url.path())
}

pub fn server(
    server: &Server,
    did: &str,
    numbers: &Numbers,
    characters: &[(String, u32)],
    can_hide: bool,
) -> String {
    let row = |(name, level): &(String, u32)| {
        let link = path(&[&server.id, "characters", name]);
        let name = escape(name);
        format!("<tr><td><a href=\"{link}\">{name}</a></td><td>{level}</td></tr>\n")
    };
    let rows: String = characters.iter().map(row).collect();
    let list = if rows.is_empty() {
        "<p>None yet.</p>".into()
    } else {
        format!("<table>\n<tr><th>Name</th><th>Level</th></tr>\n{rows}</table>")
    };
    let first = if characters.len() < numbers.characters as usize {
        format!("<p>These are the first {}.</p>\n", characters.len())
    } else {
        String::new()
    };
    let heard = numbers.heard.as_ref().map_or(String::new(), |day| {
        format!("<p>It last reported on {day}.</p>\n")
    });
    let (host, port, did) = (escape(&server.host), server.port, escape(did));
    let hide = if can_hide {
        moderate(&server.id, None, true, "Hide this server")
    } else {
        String::new()
    };
    let body = format!(
        "<p><code>{host}:{port}</code></p>\n<p><small><code>{did}</code></small></p>\n\
         <p>{numbers}</p>\n{heard}\
         <h2>Public characters</h2>\n{first}{list}\n{hide}<p><a href=\"/\">All servers</a></p>"
    );
    page(&escape(&server.name), &body)
}

/// A button for moderators. It's for a whole server without the DID and ID of a `character`.
fn moderate(server: &str, character: Option<(&str, u32)>, hide: bool, label: &str) -> String {
    let server = escape(server);
    let character = character.map_or(String::new(), |(did, id)| {
        let did = escape(did);
        format!(
            "<input type=\"hidden\" name=\"did\" value=\"{did}\">\
             <input type=\"hidden\" name=\"id\" value=\"{id}\">"
        )
    });
    format!(
        "<form method=\"post\" action=\"/moderation\">\
         <input type=\"hidden\" name=\"server\" value=\"{server}\">{character}\
         <button name=\"hide\" value=\"{hide}\">{label}</button></form>\n"
    )
}

pub fn hide_character(server: &str, did: &str, id: u32) -> String {
    moderate(server, Some((did, id)), true, "Hide this character")
}

/// What's hidden, for moderators. `hidden` has the IDs of servers, and who hid them.
pub fn moderation(
    servers: &[Server],
    hidden: &HashMap<String, String>,
    characters: &[Hidden],
) -> String {
    let row = |name: &str, about: &str, by: &str, button: &str| {
        let by = escape(by);
        format!(
            "<tr><td>{name}<br><small>{about}<br>Hidden by {by}</small></td><td>{button}</td></tr>\n"
        )
    };
    let server = |it: &Server| {
        let by = hidden.get(&it.id)?;
        let button = moderate(&it.id, None, false, "Show again");
        let about = if it.host.is_empty() {
            "not listed anymore".into()
        } else {
            format!("{}:{}", escape(&it.host), it.port)
        };
        Some(row(&escape(&it.name), &about, by, &button))
    };
    let character = |it: &Hidden| {
        let name = match &it.name {
            Some(name) => escape(name),
            None => "<i>Not public anymore</i>".into(),
        };
        let server = escape(server_name(servers, &it.server));
        let about = format!("{server}, of {}", escape(&it.did));
        let button = moderate(&it.server, Some((&it.did, it.id)), false, "Show again");
        row(&name, &about, &it.by, &button)
    };
    let table = |rows: String| {
        if rows.is_empty() {
            "<p>None.</p>".into()
        } else {
            format!("<table>\n{rows}</table>")
        }
    };
    let servers = table(servers.iter().filter_map(server).collect());
    let characters = table(characters.iter().map(character).collect());
    let body = format!(
        "<p>To hide a character or a server, open its page and press the button at the end. It's \
         only hidden from this site: a character's record stays in its player's account, and people \
         can still play on a hidden server.</p>\n\
         <h2>Characters</h2>\n{characters}\n<h2>Servers</h2>\n{servers}\n\
         <p><a href=\"/\">Start page</a></p>"
    );
    page("Hidden", &body)
}

/// Who's signed in on this site.
pub struct Visitor {
    pub did: String,
    pub handle: Option<String>,
    /// How many characters they have here, also private ones.
    pub characters: u64,
    pub is_moderator: bool,
}

fn card(visitor: Option<&Visitor>) -> String {
    let Some(visitor) = visitor else {
        return "<div class=\"card\"><p>You're not signed in.</p>\n\
                <p><a class=\"button\" href=\"/sign-in\">Sign in</a></p></div>\n"
            .into();
    };
    let did = escape(&visitor.did);
    // They can sign in with their DID instead.
    let name = visitor.handle.as_ref().map_or(String::new(), |handle| {
        format!("<b>{}</b><br>", escape(handle))
    });
    let characters = count(visitor.characters, "character");
    let moderation = if visitor.is_moderator {
        " <a href=\"/moderation\">Moderation</a>"
    } else {
        ""
    };
    format!(
        "<div class=\"card\"><p>{name}<small><code>{did}</code></small></p>\n\
         <form method=\"post\" action=\"/account/sign-out\">\
         <a href=\"/account\">{characters}</a>{moderation} <button>Sign out</button></form></div>\n"
    )
}

/// `visitor` is nothing if nobody is signed in.
pub fn home(servers: &[(Server, Numbers)], key: &str, visitor: Option<&Visitor>) -> String {
    let card = card(visitor);
    let servers: String = servers
        .iter()
        .map(|(server, numbers)| {
            let (host, name) = (escape(&server.host), escape(&server.name));
            let (link, port) = (path(&[&server.id]), server.port);
            format!(
                "<li><a href=\"{link}\">{name}</a> (<code>{host}:{port}</code>)<br>\
                 <small>{numbers}</small></li>\n"
            )
        })
        .collect();
    let body = format!(
        "{card}<p>Log in to Asheron's Call servers with your AT Protocol identity, such as a \
         Bluesky account, instead of a password. Your launcher opens this site when it \
         needs it.</p>\n\
         <h2>Servers</h2>\n<ul>\n{servers}</ul>\n\
         <h2>For operators</h2>\n<p>Anyone can list a \
         <a href=\"https://github.com/amoeba/gromnie\">gromnie-server</a>. \
         <code>gromnie-server setup</code> asks for everything, and then \
         <code>gromnie-server run</code> starts it.</p>\n\
         <p>For a server that isn't listed, this public key is for its \
         <code>--ticket-key</code>:</p>\n<p><code>{key}</code></p>\n\
         <p>This is an experiment. It can change or disappear at any time.</p>"
    );
    page("Asheron's Call sign-in", &body)
}

fn server_name<'a>(servers: &'a [Server], id: &'a str) -> &'a str {
    let server = servers.iter().find(|it| it.id == id);
    server.map_or(id, |it| &it.name)
}

/// `address` is where the record is, if everyone can read it. `end` is HTML for the end.
pub fn character(
    server: &str,
    sheet: &Sheet,
    address: Option<&str>,
    day: &str,
    end: &str,
) -> String {
    let row = |name: &str, value: u32| {
        let name = escape(name);
        format!("<tr><td>{name}</td><td>{value}</td></tr>\n")
    };
    let values =
        |values: &[Value]| -> String { values.iter().map(|it| row(&it.name, it.value)).collect() };
    let skills = |title: &str, wanted: Advancement| {
        let skills = sheet.skills.iter().filter(|it| it.advancement == wanted);
        let rows: String = skills.map(|it| row(&it.name, it.value)).collect();
        if rows.is_empty() {
            return rows;
        }
        format!("<h2>{title} skills</h2>\n<table>\n{rows}</table>\n")
    };
    let title = sheet.title.as_deref().map(escape);
    let title = title.map_or(String::new(), |title| format!("<p>{title}</p>\n"));
    let [gender, heritage, server] = [&sheet.gender, &sheet.heritage, server].map(escape);
    let address = address.map(escape).map_or(String::new(), |address| {
        format!(" The player's copy is at <code>{address}</code>")
    });
    let body = format!(
        "{title}<p>Level {} {gender} {heritage} on {server}</p>\n\
         <h2>Attributes</h2>\n<table>\n{}</table>\n\
         <h2>Vitals</h2>\n<table>\n{}</table>\n{}{}\
         <p>As of {day}, signed by the server.{address}</p>\n{end}",
        sheet.level,
        values(&sheet.attributes),
        values(&sheet.vitals),
        skills("Specialized", Advancement::Specialized),
        skills("Trained", Advancement::Trained),
    );
    page(&escape(&sheet.name), &body)
}

pub struct Account<'a> {
    pub did: &'a str,
    pub player: &'a Player,
    /// Whether this can also write private records. `None` if it can't write any.
    pub private: Option<bool>,
    /// Whether there can be private records, also of characters that this forgot.
    pub private_left: bool,
    pub characters: &'a [Character],
    pub servers: &'a [Server],
    /// Whether not all choices worked.
    pub unsaved: bool,
    /// Whether not everything could be deleted.
    pub undeleted: bool,
}

pub fn account(account: &Account) -> String {
    let who = escape(account.player.handle.as_deref().unwrap_or(account.did));
    let unsaved = if account.unsaved {
        "<p class=\"error\">Your provider didn't do all of that. Some records can still be where \
         they were. Save once more to try again, or sign in again if this site isn't allowed to \
         write them anymore.</p>\n"
    } else if account.undeleted {
        "<p class=\"error\">Your provider didn't delete all of it. Until it does, this site doesn't \
         write new records. Press Delete everything again to try once more, or sign in again if \
         this site isn't allowed to change your records anymore.</p>\n"
    } else {
        ""
    };
    let footer = "<form method=\"post\" action=\"/account/sign-out\"><button>Sign out</button>\
                    </form>\n<p><a href=\"/\">Start page</a></p>";
    let left = if account.private_left && account.private != Some(true) {
        "<p>Some private records are still at your provider, and this site isn't allowed to change \
         them. To move or delete them, <a href=\"/sign-in\">sign in again</a> and allow it to use \
         your spaces.</p>\n"
    } else {
        ""
    };
    let Some(private) = account.private else {
        let body = format!(
            "<p>You're signed in as {who}.</p>\n{unsaved}\
             <p>This site doesn't keep your characters. If you want that, \
             <a href=\"/sign-in\">sign in again</a> with the tick. Records that it wrote before \
             can still be at your provider. It deletes them if you sign in with the tick, and then \
             choose to delete everything.</p>\n{left}{footer}"
        );
        return page("Your characters", &body);
    };

    let options = |chosen: Place| -> String {
        let option = |place: Place| {
            let label = match place {
                Place::Public => "Public",
                Place::Private => "Private",
                Place::Nowhere => "Not uploaded",
            };
            let selected = if place == chosen { " selected" } else { "" };
            let disabled = if place == Place::Private && !private {
                " disabled"
            } else {
                ""
            };
            let name = place.name();
            format!("<option value=\"{name}\"{selected}{disabled}>{label}</option>")
        };
        Place::ALL.map(option).concat()
    };
    let row = |it: &Character| {
        let [name, server, id] = [
            &it.name,
            server_name(account.servers, &it.server),
            &it.server,
        ]
        .map(escape);
        let key = format!("{id}/{}", it.id);
        let link = if it.record.is_some() {
            format!("<a href=\"/account/characters/{key}\">{name}</a>")
        } else {
            name.clone()
        };
        let can_go = match it.place {
            Place::Public => true,
            Place::Private => private,
            Place::Nowhere => false,
        };
        let waits = if can_go && it.record.is_none() {
            ", uploaded when you next play"
        } else {
            ""
        };
        // Otherwise others don't see it anyway.
        let hidden = if it.is_hidden && it.place == Place::Public {
            ", hidden by a moderator"
        } else {
            ""
        };
        let options = options(it.place);
        format!(
            "<tr><td>{link}<br><small>{server}{waits}{hidden}</small></td><td><select name=\"{key}\" \
             aria-label=\"{name}\">{options}</select></td></tr>\n"
        )
    };
    let rows: String = account.characters.iter().map(row).collect();
    let none = if rows.is_empty() {
        "<p>None yet. They appear here after you play on a server that sends them, with an \
         account that you log in to with this identity.</p>\n"
    } else {
        ""
    };
    let missing = if private {
        ""
    } else {
        "<p>Your provider didn't let this site store anything private. Not all of them can yet. \
         Characters that you made private before aren't uploaded.</p>\n"
    };
    let new = options(account.player.new);
    let body = format!(
        "<p>You're signed in as {who}.</p>\n{unsaved}\
         <form method=\"post\" action=\"/account\">\n{none}\
         <table>\n{rows}<tr><td>New characters</td><td><select name=\"new\" \
         aria-label=\"New characters\">{new}</select></td></tr>\n</table>\n\
         <p><button>Save</button></p>\n</form>\n{missing}{left}\
         <p><b>Public:</b> the sheet is in your public repository and on this site. Everyone can \
         see that the character is yours, and roughly when you last played.</p>\n\
         <p><b>Private:</b> the sheet is in a space of yours that others can't read. It isn't \
         encrypted: the operators of your provider, of the game server and of this site can still \
         read it.</p>\n\
         <p><b>Not uploaded:</b> this site keeps the name, so that you can change your mind, and \
         no sheet.</p>\n\
         <p>If a character isn't public anymore, this site deletes its public record. Others can \
         have copied it before.</p>\n\
         <h2>Stop</h2>\n\
         <form method=\"post\" action=\"/account/delete\"><p>This deletes all records that this \
         site wrote for you, and it can't write any more. If you allow it again later, nothing is \
         uploaded until you choose that here.</p>\n\
         <p><button>Delete everything</button></p></form>\n{footer}"
    );
    page("Your characters", &body)
}

/// Ask for the player's handle. `error` is what went wrong with it before. Without a
/// `request`, it's for this site itself.
pub fn sign_in(
    request: Option<&Request>,
    handle: &str,
    publish: bool,
    error: Option<&str>,
) -> String {
    let error = error.map_or(String::new(), |error| {
        format!("<p class=\"error\">{}</p>\n", escape(error))
    });
    let handle = escape(handle);
    let tick = |it| if it { " checked" } else { "" };
    let publish = tick(publish);
    let mut title = "Sign in";
    let [mut why, mut hidden, mut elsewhere] = [String::new(), String::new(), String::new()];
    if let Some(request) = request {
        title = "Sign in to play";
        why = "<p>Your launcher can then log in to Asheron's Call servers as you, until you log \
               out there. Only go on if you just started this yourself.</p>\n"
            .into();
        let (port, challenge) = (request.port, escape(&request.challenge));
        hidden = format!(
            "<input type=\"hidden\" name=\"port\" value=\"{port}\">\n\
             <input type=\"hidden\" name=\"challenge\" value=\"{challenge}\">\n"
        );
        let checked = tick(request.elsewhere);
        elsewhere = format!(
            "<label class=\"box\"><input type=\"checkbox\" name=\"elsewhere\" \
             value=\"true\"{checked}>I started this on another computer</label>\n"
        );
    }
    let body = format!(
        r#"{why}{error}<form method="post" action="/sign-in">
{hidden}<label for="handle">Your handle</label>
<input id="handle" name="handle" value="{handle}" placeholder="you.bsky.social" autocomplete="username" autocapitalize="none" spellcheck="false" required autofocus>
{elsewhere}<label class="box"><input type="checkbox" name="publish" value="true"{publish}>Keep my characters in my account, and show the public ones here</label>
<button>Sign in</button>
</form>
<p>You sign in at your own provider. This site never sees your password. It learns who you are, and the operators of servers that you play on can see that too.</p>
<p>With the tick, your provider asks if this site can write records of your characters, both public and private ones. New characters are <b>public</b> unless you choose something else on <a href="/account">your characters' page</a>: everyone can see which ones are yours, and roughly when you last played.</p>
<p>Without it, this site stops writing and showing them. The records at your provider stay until you delete them.</p>"#
    );
    page(title, &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_says_if_its_list_is_cut() {
        let here = Server {
            id: "here".into(),
            name: "Here".into(),
            host: "a".into(),
            port: 1,
            record_key: None,
            is_built_in: true,
        };
        let listed = [("Ann".into(), 2), ("Bob".into(), 1)];
        for (characters, is_cut) in [(2, false), (3, true)] {
            let numbers = Numbers {
                accounts: Some(1),
                characters,
                heard: None,
            };
            let page = server(&here, "did:web:a", &numbers, &listed, false);
            assert_eq!(page.contains("the first 2"), is_cut, "{page}");
            assert!(page.contains("1 account,"), "{page}");
        }
    }
}
