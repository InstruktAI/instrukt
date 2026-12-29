//! T3's readings of its computer: calm and mostly idle until a test says
//! otherwise.
use serde_json::{Value, json};
use std::net::TcpStream;
use std::path::Path;

use super::super::TestEnv;

fn reading(dir: &Path, file: &str, default: Value) -> Value {
    std::fs::read(dir.join(file)).map_or(default, |bytes| serde_json::from_slice(&bytes).unwrap())
}

/// `env`'s T3 grades the pressure on `kind` (`cpu`, `memory`, `disk`) as
/// `level`.
pub fn grade(env: &TestEnv, kind: &str, level: &str) {
    env.readiness_server();
    let dir = env.path("t3-readiness");
    let mut pressure = reading(&dir, "pressure.json", calm());
    pressure[kind] = level.into();
    std::fs::write(dir.join("pressure.json"), pressure.to_string()).unwrap();
}

/// `env`'s computer has `cores`, of which the share `used` is busy.
pub fn load(env: &TestEnv, cores: u32, used: f64) {
    env.readiness_server();
    let reading = json!({"cpuUtilization": used, "cpuCount": cores});
    std::fs::write(env.path("t3-readiness/resources.json"), reading.to_string()).unwrap();
}

fn calm() -> Value {
    json!({"memory":"none","cpu":"none","io":"none","disk":"none","diskFreeBytes":null,
        "heaviestAgents":[]})
}

pub fn resources(dir: &Path) -> Value {
    reading(
        dir,
        "resources.json",
        json!({"cpuUtilization": 0.1, "cpuCount": 8}),
    )
}

/// `subscribeServerConfig`: the configuration first, then the present
/// pressure when it was asked for.
pub fn stream(dir: &Path, socket: &mut tungstenite::WebSocket<TcpStream>, request: &Value) {
    let mut events = vec![json!({"version":1,"type":"snapshot","config":{}})];
    if request["payload"]["hostPressure"] == true {
        events.push(json!({"version":1,"type":"hostPressureUpdated",
            "payload":reading(dir, "pressure.json", calm())}));
    }
    for event in events {
        let chunk = json!({"_tag":"Chunk","requestId":request["id"],"values":[event]});
        if socket
            .send(tungstenite::Message::Text(chunk.to_string().into()))
            .is_err()
        {
            return;
        }
        let _ = socket.read();
    }
    // Open until its client leaves.
    while socket.read().is_ok() {}
}
