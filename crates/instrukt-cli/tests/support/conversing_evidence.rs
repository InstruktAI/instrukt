//! What a conversations fixture shows when one of its waits runs out: how far
//! the first message got through the runner, read from the fixture's own home
//! and its NATS server while they still exist.
//!
//! Evidence is read only when a wait times out, so passing runs pay nothing
//! beyond registering three paths. Every part is bounded in size and time, and
//! a part that cannot be read says so in its place: the evidence never hides
//! the timeout it accompanies.
use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use instrukt_runner::transport::CONVERSATIONS_STREAM;

/// How much of the end of the runner's log is kept.
const LOG_TAIL_BYTES: u64 = 32 * 1024;
/// How many of the most recently updated turns are kept.
const TURN_ROWS: usize = 40;
/// How long the NATS server is given to answer.
const NATS_BOUND: Duration = Duration::from_secs(5);

/// What one fixture's runner leaves where the fixture can read it.
struct Source {
    id: u64,
    instrukt_home: PathBuf,
    log_dir: PathBuf,
    nats_url: Option<String>,
}

thread_local! {
    // A scenario runs on one thread, and scenarios share a process: each
    // reads only its own fixtures.
    static SOURCES: RefCell<Vec<Source>> = const { RefCell::new(Vec::new()) };
    static NEXT: Cell<u64> = const { Cell::new(0) };
}

/// A fixture's evidence sources, withdrawn when it is dropped.
pub struct Registration(u64);

impl Drop for Registration {
    fn drop(&mut self) {
        SOURCES.with(|sources| sources.borrow_mut().retain(|source| source.id != self.0));
    }
}

/// Makes the runner of a fixture on this thread readable by [`collect`].
pub fn register(
    instrukt_home: PathBuf,
    log_dir: PathBuf,
    nats_url: Option<String>,
) -> Registration {
    let id = NEXT.with(|next| {
        next.set(next.get() + 1);
        next.get()
    });
    SOURCES.with(|sources| {
        sources.borrow_mut().push(Source {
            id,
            instrukt_home,
            log_dir,
            nats_url,
        });
    });
    Registration(id)
}

/// The evidence of every fixture on this thread, or nothing when there is
/// none.
pub fn collect() -> String {
    SOURCES.with(|sources| {
        let mut out = String::new();
        for source in sources.borrow().iter() {
            let _ = writeln!(out, "\n--- stalled fixture: runner evidence ---");
            let _ = writeln!(
                out,
                "runner log ({}):",
                source.log_dir.join("run.log").display()
            );
            let _ = writeln!(out, "{}", log_tail(&source.log_dir.join("run.log")));
            let _ = writeln!(out, "conversation_turns (newest {TURN_ROWS} by update):");
            let _ = writeln!(out, "{}", turns(&source.instrukt_home));
            let _ = writeln!(out, "{CONVERSATIONS_STREAM} and its consumers:");
            let _ = writeln!(out, "{}", stream(source.nats_url.as_deref()));
        }
        out
    })
}

fn log_tail(path: &Path) -> String {
    let read = || -> std::io::Result<String> {
        let mut file = std::fs::File::open(path)?;
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(LOG_TAIL_BYTES)))?;
        let mut bytes = Vec::new();
        file.take(LOG_TAIL_BYTES).read_to_end(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        Ok(if length > LOG_TAIL_BYTES {
            format!("[earlier output left out]\n{text}")
        } else if text.is_empty() {
            "[the log is empty]".to_owned()
        } else {
            text
        })
    };
    read().unwrap_or_else(|error| format!("[not readable: {error}]"))
}

fn turns(instrukt_home: &Path) -> String {
    use instrukt_core::state_db::rusqlite::{Connection, OpenFlags, types::ValueRef};

    let db_path = instrukt_home.join("state/instrukt.db");
    let read = || -> instrukt_core::state_db::rusqlite::Result<String> {
        let db = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(Duration::from_secs(2))?;
        let mut statement = db.prepare(&format!(
            "SELECT * FROM conversation_turns ORDER BY updated_at DESC LIMIT {TURN_ROWS}"
        ))?;
        let columns = statement
            .column_names()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let mut rows = statement.query([])?;
        let mut out = String::new();
        while let Some(row) = rows.next()? {
            let fields = columns
                .iter()
                .enumerate()
                .map(|(index, name)| {
                    let value = match row.get_ref(index)? {
                        ValueRef::Null => "null".to_owned(),
                        ValueRef::Integer(number) => number.to_string(),
                        ValueRef::Real(number) => number.to_string(),
                        ValueRef::Text(text) => String::from_utf8_lossy(text).into_owned(),
                        ValueRef::Blob(blob) => format!("<{} bytes>", blob.len()),
                    };
                    Ok(format!("{name}={value}"))
                })
                .collect::<instrukt_core::state_db::rusqlite::Result<Vec<_>>>()?;
            let _ = writeln!(out, "  {}", fields.join(" "));
        }
        Ok(if out.is_empty() {
            "  [no turn recorded]".to_owned()
        } else {
            out.trim_end().to_owned()
        })
    };
    read().unwrap_or_else(|error| format!("  [not readable: {error}]"))
}

fn stream(url: Option<&str>) -> String {
    let Some(url) = url else {
        return "  [the fixture has no NATS server of its own]".to_owned();
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => return format!("  [no runtime to ask the server: {error}]"),
    };
    runtime
        .block_on(async { tokio::time::timeout(NATS_BOUND, describe(url)).await })
        .unwrap_or_else(|_| format!("  [the server gave no answer within {NATS_BOUND:?}]"))
}

async fn describe(url: &str) -> String {
    use async_nats::jetstream;

    let client = match async_nats::connect(url).await {
        Ok(client) => client,
        Err(error) => return format!("  [not connectable: {error}]"),
    };
    let js = jetstream::new(client);
    let mut stream = match js.get_stream(CONVERSATIONS_STREAM).await {
        Ok(stream) => stream,
        Err(error) => return format!("  [the stream is not there: {error}]"),
    };
    let mut out = String::new();
    match stream.info().await {
        Ok(info) => {
            let state = &info.state;
            let _ = writeln!(
                out,
                "  stream: created={} messages={} first_seq={} last_seq={} first_at={} last_at={} consumers={}",
                info.created,
                state.messages,
                state.first_sequence,
                state.last_sequence,
                state.first_timestamp,
                state.last_timestamp,
                state.consumer_count,
            );
        }
        Err(error) => {
            let _ = writeln!(out, "  stream: [not readable: {error}]");
        }
    }
    // The durable's name carries the computer it belongs to: every reader of
    // the stream is described, and the stream has few.
    use futures_util::StreamExt as _;
    let mut names = stream.consumer_names();
    let mut readers = Vec::new();
    while let Some(name) = names.next().await {
        match name {
            Ok(name) => readers.push(name),
            Err(error) => {
                let _ = writeln!(out, "  consumers: [not listable: {error}]");
                break;
            }
        }
    }
    if readers.is_empty() {
        let _ = writeln!(out, "  consumer: [none exists]");
    }
    for name in readers {
        match stream.consumer_info(&name).await {
            Ok(info) => {
                let _ = writeln!(
                    out,
                    "  consumer {name}: created={} delivered_consumer_seq={} delivered_stream_seq={} ack_floor_stream_seq={} ack_pending={} redelivered={} waiting={} unread={}",
                    info.created,
                    info.delivered.consumer_sequence,
                    info.delivered.stream_sequence,
                    info.ack_floor.stream_sequence,
                    info.num_ack_pending,
                    info.num_redelivered,
                    info.num_waiting,
                    info.num_pending,
                );
            }
            Err(error) => {
                let _ = writeln!(out, "  consumer {name}: [not readable: {error}]");
            }
        }
    }
    out.trim_end().to_owned()
}
