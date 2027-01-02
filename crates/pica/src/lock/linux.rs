//! Polkit, which has the desktop ask for the user's password or finger. What apps may ask for
//! is in files that only an administrator can add, so somebody has to put Pica's there once.

use gpui::{App, MouseDownEvent, MouseMoveEvent, ScrollEvent, Subscription, Window};
use std::{
    cell::{Cell, OnceCell},
    collections::HashMap,
    path::Path,
    time::{Duration, Instant},
};
use zbus::{Connection, Variant};

pub const BEHIND: &str = "In the sidebar, behind your own password.";

/// What's asked for. The words are in the file with this name.
const ACTION: &str = "io.github.zz85.pica.show-hidden";
const FILE: &str = "io.github.zz85.pica.policy";
const FOLDER: &str = "/usr/share/polkit-1/actions";

/// What polkit says: whether it's them, whether somebody would have to be asked for that, and
/// more about it.
type Answer = (bool, bool, HashMap<String, String>);

/// Whether the person in front of the computer is its user. An error says why that
/// can't be found out.
pub fn ask(_: &str) -> impl Future<Output = Result<bool, String>> + use<> {
    async {
        let answer = check().await;
        // Typing that was elsewhere, and may have taken a while.
        touched();
        understood(answer)
    }
}

async fn check() -> zbus::Result<Answer> {
    const MAY_ASK: u32 = 1;
    let system = Connection::system().await?;
    let name = system.unique_name().map_or("", |name| name.as_str());
    // Whoever has this connection, which is Pica.
    let who = (
        "system-bus-name",
        HashMap::from([("name", Variant::from(name))]),
    );
    let details = HashMap::<&str, &str>::new();
    let answer = system
        .call_method(
            Some("org.freedesktop.PolicyKit1"),
            "/org/freedesktop/PolicyKit1/Authority",
            Some("org.freedesktop.PolicyKit1.Authority"),
            "CheckAuthorization",
            &(who, ACTION, details, MAY_ASK, ""),
        )
        .await?;
    answer.body().deserialize()
}

/// Anything that isn't a clear yes is none.
fn understood(answer: zbus::Result<Answer>) -> Result<bool, String> {
    match answer {
        Ok((true, ..)) => Ok(true),
        // It would have to ask, but there's nobody to do that.
        Ok((false, true, _)) => Err("Nothing on this desktop asks for passwords. \
             That's called a polkit agent"
            .into()),
        // They thought better of it, or didn't know the password.
        Ok((false, false, _)) => Ok(false),
        Err(zbus::Error::MethodError(_, Some(why), _)) if why.contains("not registered") => {
            let program = std::env::current_exe().unwrap_or_default();
            let file = program.parent().unwrap_or(Path::new("")).join(FILE);
            Err(format!(
                "This system has to know what to ask. In a terminal, once: \
                 sudo cp \"{}\" {FOLDER}",
                file.display()
            ))
        }
        Err(error) => Err(format!(
            "Polkit, which asks for your password, doesn't answer: {error}"
        )),
    }
}

thread_local! {
    /// When somebody last did something in the window.
    static TOUCHED: Cell<Option<Instant>> = const { Cell::new(None) };
    static KEYS: OnceCell<Subscription> = const { OnceCell::new() };
}

fn touched() {
    TOUCHED.set(Some(Instant::now()));
}

/// Takes note of whether somebody is there, to be called while the window is drawn. Every
/// desktop has another way to say that, if it has any. So only what's done in Pica counts.
pub fn heed(window: &mut Window, cx: &mut App) {
    KEYS.with(|keys| {
        keys.get_or_init(|| cx.intercept_keystrokes(|_, _, _| touched()));
    });
    window.on_mouse_event(|_: &MouseMoveEvent, _, _, _| touched());
    window.on_mouse_event(|_: &MouseDownEvent, _, _, _| touched());
    window.on_mouse_event(|_: &ScrollEvent, _, _, _| touched());
}

/// How long nobody has used the mouse or a key.
pub fn idle() -> Duration {
    TOUCHED.get().map_or(Duration::MAX, |last| last.elapsed())
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::executor::block_on;
    use std::{
        io::{BufRead as _, BufReader},
        process::{Command, Stdio},
    };

    #[test]
    fn only_a_clear_yes_counts() {
        let none = HashMap::new;
        assert_eq!(understood(Ok((true, false, none()))), Ok(true));
        let dismissed = HashMap::from([("polkit.dismissed".into(), "true".into())]);
        assert_eq!(understood(Ok((false, false, dismissed))), Ok(false));
        assert_eq!(understood(Ok((false, false, none()))), Ok(false));
        let nobody = understood(Ok((false, true, none()))).unwrap_err();
        assert!(nobody.contains("agent"), "{nobody}");
        let error = understood(Err(zbus::Error::InvalidReply)).unwrap_err();
        assert!(error.contains("doesn't answer"), "{error}");
    }

    #[test]
    fn time_passes_while_nobody_is_there() {
        assert_eq!(idle(), Duration::MAX);
        touched();
        assert!(idle() < Duration::from_secs(1));
    }

    /// Before the file is in its place.
    #[test]
    #[ignore = "it takes polkit, without Pica's file"]
    fn polkit_has_to_know_the_question() {
        let why = block_on(ask("")).unwrap_err();
        assert!(why.contains(FILE) && why.contains(FOLDER), "{why}");
    }

    /// `PICA_PASSWORD` is that of whoever runs this.
    #[test]
    #[ignore = "it takes polkit with Pica's file, and a password"]
    fn polkit_asks_who_it_is() {
        // Nobody is there to ask.
        assert!(block_on(ask("")).unwrap_err().contains("agent"));
        let right = std::env::var("PICA_PASSWORD").unwrap();
        for (password, is_user) in [(&*right, true), ("something else", false), (&*right, true)] {
            let mut agent = Command::new("python3")
                .arg(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../.github/trial/agent.py"
                ))
                .arg(std::process::id().to_string())
                .env("PICA_PASSWORD", password)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut said = BufReader::new(agent.stdout.take().unwrap()).lines();
            assert_eq!(said.next().unwrap().unwrap(), "ready");
            assert_eq!(block_on(ask("")), Ok(is_user));
            let rest: Vec<String> = said.map_while(Result::ok).collect();
            agent.wait().unwrap();
            let asked = rest.join("\n");
            assert!(asked.contains("hidden photos"), "{asked}");
        }
    }
}
