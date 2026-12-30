//! T3's readings of its computer: calm and mostly idle until a test says
//! otherwise.
use serde_json::{Value, json};
use std::net::TcpStream;
use std::path::Path;
use std::time::{Duration, Instant};

use super::super::TestEnv;

/// While present in `t3-readiness`, `subscribeServerConfig` drops open
/// pressure streams so tests can verify broken-connection behavior.
const STREAM_OFF: &str = "pressure-stream-off";

fn reading(dir: &Path, file: &str, default: Value) -> Value {
    std::fs::read(dir.join(file)).map_or(default, |bytes| serde_json::from_slice(&bytes).unwrap())
}

/// `env`'s T3 grades the pressure on `kind` (`cpu`, `memory`, `disk`) as
/// `level`.
pub fn grade(env: &TestEnv, kind: &str, level: &str) {
    grade_since(env, kind, level, None);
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
    std::fs::write(dir.join("pressure.json"), pressure.to_string()).unwrap();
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
    let _ = socket
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(20)));
    while authorized() && !dir.join(STREAM_OFF).exists() && dir.exists() {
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
