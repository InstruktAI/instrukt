//! T3's readings of its computer: calm and mostly idle until a test says
//! otherwise.
use serde_json::{Value, json};
use std::io::Write as _;
use std::net::TcpStream;
use std::path::Path;
use std::time::{Duration, Instant};

use super::super::TestEnv;

/// While present in `t3-readiness`, `subscribeServerConfig` drops open
/// pressure streams so tests can verify broken-connection behavior.
const STREAM_OFF: &str = "pressure-stream-off";
const STREAMS_LOG: &str = "pressure-streams.log";
const ACKED_LOG: &str = "pressure-acked.log";
const DROPPED_LOG: &str = "pressure-dropped.log";

fn reading(dir: &Path, file: &str, default: Value) -> Value {
    std::fs::read(dir.join(file)).map_or(default, |bytes| serde_json::from_slice(&bytes).unwrap())
}

fn append_line(dir: &Path, file: &str, line: &str) {
    let mut handle = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(file))
        .unwrap();
    writeln!(handle, "{line}").unwrap();
}

fn line_count(dir: &Path, file: &str) -> usize {
    std::fs::read_to_string(dir.join(file))
        .map(|text| text.lines().count())
        .unwrap_or(0)
}

fn write_pressure_atomic(dir: &Path, pressure: &Value) {
    let tmp = dir.join("pressure.json.next");
    std::fs::write(&tmp, pressure.to_string()).unwrap();
    std::fs::rename(&tmp, dir.join("pressure.json")).unwrap();
}

/// `env`'s T3 grades the pressure on `kind` (`cpu`, `memory`, `disk`, `io`) as
/// `level`.
pub fn grade(env: &TestEnv, kind: &str, level: &str) {
    grade_since(env, kind, level, None);
}

/// Atomically updates multiple pressure grades (`cpu`, `memory`, `disk`, `io`)
/// in a single `pressure.json` replacement so streaming readers never observe
/// an intermediate state between separate writes.
pub fn grades(env: &TestEnv, updates: &[(&str, &str)]) {
    env.readiness_server();
    let dir = env.path("t3-readiness");
    let mut pressure = reading(&dir, "pressure.json", calm());
    for &(kind, level) in updates {
        pressure[kind] = level.into();
        if let Some(map) = pressure
            .as_object_mut()
            .and_then(|obj| obj.get_mut("severeSince"))
            .and_then(Value::as_object_mut)
        {
            map.remove(kind);
        }
    }
    write_pressure_atomic(&dir, &pressure);
}

/// `env`'s T3 grades the pressure on `kind` (`cpu`, `memory`, `disk`) as
/// `level`, optionally recording `severeSince[kind]` in epoch milliseconds.
pub fn grade_since(env: &TestEnv, kind: &str, level: &str, since_ms: Option<i64>) {
    env.readiness_server();
    let dir = env.path("t3-readiness");
    let mut pressure = reading(&dir, "pressure.json", calm());
    pressure[kind] = level.into();
    let severe_since = pressure
        .as_object_mut()
        .unwrap()
        .entry("severeSince")
        .or_insert_with(|| json!({}));
    if let Some(map) = severe_since.as_object_mut() {
        match since_ms {
            Some(ms) => {
                map.insert(kind.to_owned(), json!(ms));
            }
            None => {
                map.remove(kind);
            }
        }
    }
    write_pressure_atomic(&dir, &pressure);
}

/// Controls whether `subscribeServerConfig` drops open pressure streams.
pub fn stream_off(env: &TestEnv, off: bool) {
    env.readiness_server();
    let path = env.path("t3-readiness").join(STREAM_OFF);
    if off {
        std::fs::write(path, b"off").unwrap();
    } else {
        let _ = std::fs::remove_file(path);
    }
}

/// Number of `subscribeServerConfig` (`hostPressure: true`) streams that have
/// delivered and received acknowledgment for their initial pressure reading.
pub fn stream_count(env: &TestEnv) -> usize {
    line_count(&env.path("t3-readiness"), STREAMS_LOG)
}

/// Total number of `hostPressureUpdated` chunks acknowledged by clients.
pub fn acked_count(env: &TestEnv) -> usize {
    line_count(&env.path("t3-readiness"), ACKED_LOG)
}

/// Number of open pressure streams terminated due to `stream_off(true)`.
pub fn dropped_count(env: &TestEnv) -> usize {
    line_count(&env.path("t3-readiness"), DROPPED_LOG)
}

/// `env`'s computer has `cores`, of which the share `used` is busy.
pub fn load(env: &TestEnv, cores: u32, used: f64) {
    env.readiness_server();
    let reading = json!({"cpuUtilization": used, "cpuCount": cores});
    std::fs::write(env.path("t3-readiness/resources.json"), reading.to_string()).unwrap();
}

fn calm() -> Value {
    json!({"memory":"none","cpu":"none","io":"none","disk":"none","diskFreeBytes":null,
        "heaviestAgents":[],"severeSince":{}})
}

pub fn resources(dir: &Path) -> Value {
    reading(
        dir,
        "resources.json",
        json!({"cpuUtilization": 0.1, "cpuCount": 8}),
    )
}

fn send_chunk(
    socket: &mut tungstenite::WebSocket<TcpStream>,
    request_id: &Value,
    event: Value,
) -> bool {
    let chunk = json!({"_tag":"Chunk","requestId":request_id,"values":[event]});
    if socket
        .send(tungstenite::Message::Text(chunk.to_string().into()))
        .is_err()
    {
        return false;
    }
    let _ = socket
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(5)));
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        match socket.read() {
            Ok(tungstenite::Message::Text(text)) => {
                if let Ok(frame) = serde_json::from_str::<Value>(&text)
                    && frame["_tag"] == "Ack"
                {
                    return true;
                }
            }
            Ok(tungstenite::Message::Ping(_) | tungstenite::Message::Pong(_)) => {}
            _ => return false,
        }
    }
    false
}

/// `subscribeServerConfig`: the configuration first, then the present
/// pressure when it was asked for, and subsequent pressure changes while open.
pub fn stream(
    dir: &Path,
    socket: &mut tungstenite::WebSocket<TcpStream>,
    request: &Value,
    authorized: &dyn Fn() -> bool,
) {
    if !send_chunk(
        socket,
        &request["id"],
        json!({"version":1,"type":"snapshot","config":{}}),
    ) {
        return;
    }
    if request["payload"]["hostPressure"] != true {
        while socket.read().is_ok() {}
        return;
    }
    let mut last = reading(dir, "pressure.json", calm());
    if !send_chunk(
        socket,
        &request["id"],
        json!({"version":1,"type":"hostPressureUpdated","payload":last}),
    ) {
        return;
    }
    append_line(dir, ACKED_LOG, &last.to_string());
    append_line(dir, STREAMS_LOG, "open");
    let _ = socket
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(20)));
    while authorized() && dir.exists() {
        if dir.join(STREAM_OFF).exists() {
            append_line(dir, DROPPED_LOG, "dropped");
            return;
        }
        let current = reading(dir, "pressure.json", calm());
        if current != last {
            if !send_chunk(
                socket,
                &request["id"],
                json!({"version":1,"type":"hostPressureUpdated","payload":current}),
            ) {
                return;
            }
            last = current;
            append_line(dir, ACKED_LOG, &last.to_string());
            let _ = socket
                .get_ref()
                .set_read_timeout(Some(Duration::from_millis(20)));
        }
        match socket.read() {
            Ok(tungstenite::Message::Close(_)) => return,
            Ok(_) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => return,
        }
    }
}
