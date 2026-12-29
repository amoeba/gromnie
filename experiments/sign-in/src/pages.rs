//! The few pages that there are.

use gromnie_server_core::{
    sheets::{Sheet, Value},
    skills::Advancement,
};

use crate::{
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
input {{ width: 100%; margin: .25rem 0 1rem; }}
input[type=checkbox] {{ width: auto; margin: 0 .5rem 0 0; }}
label.box {{ font-weight: 400; margin: 0 0 1rem; }}
output {{ display: block; font: 700 2rem/1.5 ui-monospace, monospace; letter-spacing: .1em; }}
code {{ overflow-wrap: anywhere; }}
table {{ border-collapse: collapse; width: 100%; }}
td {{ padding: .25rem 0; border-bottom: 1px solid #8884; }}
td + td {{ text-align: right; }}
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

pub fn home(servers: &[Server], key: &str) -> String {
    let servers: String = servers
        .iter()
        .map(|server| {
            let (id, name) = (escape(&server.id), escape(&server.name));
            format!("<li>{name} (<code>{id}</code>)</li>\n")
        })
        .collect();
    let body = format!(
        "<p>Log in to Asheron's Call servers with your AT Protocol identity, such as a \
         Bluesky account, instead of a password. Your launcher opens this site when it \
         needs it.</p>\n<h2>Servers</h2>\n<ul>\n{servers}</ul>\n\
         <h2>For operators</h2>\n<p>Your server takes these logins with this public \
         key:</p>\n<p><code>{key}</code></p>\n\
         <p>This is an experiment. It can change or disappear at any time.</p>"
    );
    page("Asheron's Call sign-in", &body)
}

/// `address` is where the record is.
pub fn character(server: &Server, sheet: &Sheet, address: &str, day: &str) -> String {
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
    let [gender, heritage, server, address] =
        [&sheet.gender, &sheet.heritage, &server.name, address].map(escape);
    let body = format!(
        "{title}<p>Level {} {gender} {heritage} on {server}</p>\n\
         <h2>Attributes</h2>\n<table>\n{}</table>\n\
         <h2>Vitals</h2>\n<table>\n{}</table>\n{}{}\
         <p>As of {day}, signed by the server. The player's copy is at \
         <code>{address}</code></p>",
        sheet.level,
        values(&sheet.attributes),
        values(&sheet.vitals),
        skills("Specialized", Advancement::Specialized),
        skills("Trained", Advancement::Trained),
    );
    page(&escape(&sheet.name), &body)
}

/// Ask for the player's handle. `error` is what went wrong with it before.
pub fn sign_in(request: &Request, handle: &str, publish: bool, error: Option<&str>) -> String {
    let error = error.map_or(String::new(), |error| {
        format!("<p class=\"error\">{}</p>\n", escape(error))
    });
    let [challenge, handle] = [&request.challenge, handle].map(escape);
    let port = request.port;
    let [checked, publish] =
        [request.elsewhere, publish].map(|it| if it { " checked" } else { "" });
    let body = format!(
        r#"<p>Your launcher can then log in to Asheron's Call servers as you, until you log out there. Only go on if you just started this yourself.</p>
{error}<form method="post" action="/sign-in">
<input type="hidden" name="port" value="{port}">
<input type="hidden" name="challenge" value="{challenge}">
<label for="handle">Your handle</label>
<input id="handle" name="handle" value="{handle}" placeholder="you.bsky.social" autocomplete="username" autocapitalize="none" spellcheck="false" required autofocus>
<label class="box"><input type="checkbox" name="elsewhere" value="true"{checked}>I started this on another computer</label>
<label class="box"><input type="checkbox" name="publish" value="true"{publish}>Publish my characters. So far, this only does something for testers</label>
<button>Sign in</button>
</form>
<p>You sign in at your own provider. This site never sees your password. It learns who you are, and the operators of servers that you play on can see that too.</p>
<p>If you publish your characters, your provider asks if this site can write their records. Their sheets are then public, here and at your provider: everyone can see which characters are yours, and roughly when you last played. To stop that, sign in again without the tick. That hides them here, but the records at your provider stay until you delete them.</p>"#
    );
    page("Sign in to play", &body)
}
