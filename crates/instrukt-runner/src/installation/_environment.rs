//! The environment a definition was written with, read back from its text
//! (`project/instrukt/spec/feature/runner/module-installation`, "Scheduler
//! locations and generated environments").
use super::{_services::Definition, Request};
use crate::install::{LOCATION_VARIABLES, SchedulerLocations, WakeUp};
use std::collections::BTreeMap;

/// The environment installation captured from its shell, as a registered
/// definition holds it: `PATH` and the location variables it sets.
pub(super) struct Captured {
    pub path: String,
    pub locations: BTreeMap<String, String>,
}
impl Captured {
    /// `None` for a definition that sets no `PATH`: installation writes none
    /// without it.
    pub fn read(text: &str) -> Option<Self> {
        Some(Self {
            path: value(text, "PATH")?,
            locations: LOCATION_VARIABLES
                .iter()
                .filter_map(|name| Some(((*name).to_owned(), value(text, name)?)))
                .collect(),
        })
    }
}

/// The definition `render` gives for `request`. An installation's shell is
/// the environment its services get. An inspection's is not: it renders with
/// the environment the registered definition holds, so that every remaining
/// difference is drift. An absent or unreadable definition leaves the
/// rendering as it is, and the comparison that follows reports it.
pub(super) fn as_registered<E>(
    request: &Request<'_>,
    render: impl Fn(&Request<'_>) -> Result<Definition, E>,
) -> Result<Definition, E> {
    let desired = render(request)?;
    if !request.check {
        return Ok(desired);
    }
    let Some(captured) = desired.captured() else {
        return Ok(desired);
    };
    render(&Request {
        wake: WakeUp {
            path_env: &captured.path,
            locations: SchedulerLocations {
                environment: captured.locations,
                ..request.wake.locations.clone()
            },
            ..request.wake.clone()
        },
        ..request.clone()
    })
}

/// The value of the variable `name` that a launchd plist, a systemd unit or a
/// crontab line written by instrukt sets, unescaped.
pub(super) fn value(text: &str, name: &str) -> Option<String> {
    if let Some((_, rest)) = text.split_once(&format!("<key>{name}</key>")) {
        let value = rest.trim_start().strip_prefix("<string>")?;
        return Some(
            value
                .split_once("</string>")?
                .0
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&amp;", "&"),
        );
    }
    if let Some((_, rest)) = text.split_once(&format!("\"{name}=")) {
        let mut value = String::new();
        let mut chars = rest.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => value.push(chars.next()?),
                '"' => return Some(value.replace("%%", "%")),
                c => value.push(c),
            }
        }
        return None;
    }
    // The wake-up's unit sets its `PATH` without quotes.
    if let Some((_, rest)) = text.split_once(&format!("\nEnvironment={name}=")) {
        return rest.lines().next().map(str::to_owned);
    }
    if let Some((_, rest)) = text.split_once(&format!(" {name}='")) {
        let mut value = String::new();
        let mut rest = rest;
        loop {
            let (part, tail) = rest.split_once('\'')?;
            value.push_str(part);
            match tail.strip_prefix("\\''") {
                Some(more) => {
                    value.push('\'');
                    rest = more;
                }
                None => return Some(value.replace("\\%", "%")),
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::Captured;
    use crate::install::{
        Scheduler, SchedulerLocations, WakeUp, crontab_with_wakeup, registration_files,
    };
    use instrukt_core::{config::Env, home::Home};
    use std::path::Path;

    #[test]
    fn a_wakeup_gives_back_the_environment_it_was_written_with() {
        let home = Home::at_user_home("/home/dev".into());
        let path = r#"/opt/a tool/bin:/o'brien/"x"&<y>/100%\z"#;
        let env = Env::from_pairs([
            ("T3CODE_HOME", r#"/o'brien/"x"&<y>/100%\z"#),
            ("SYSTEMD_UNIT_PATH", "/units:"),
        ]);
        let wake = WakeUp {
            home: &home,
            locations: SchedulerLocations::resolve(&home, &env).unwrap(),
            executable: Path::new("/opt/bin/instrukt"),
            path_env: path,
        };
        let mut texts = vec![crontab_with_wakeup("", &wake)];
        for scheduler in [Scheduler::Launchd, Scheduler::SystemdUser] {
            texts.push(registration_files(scheduler, &wake).remove(0).contents);
        }
        for text in texts {
            let captured = Captured::read(&text).unwrap();
            assert_eq!(captured.path, path, "{text}");
            assert_eq!(captured.locations, wake.locations.environment, "{text}");
        }
    }
}
