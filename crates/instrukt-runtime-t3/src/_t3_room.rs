//! What T3 says of its computer's room for more work: the pressure it
//! grades itself, over time, and how much of the processor is idle.
use std::time::Instant;

use instrukt_runtime::{HostRoom, HostStrain, NativeCause, RuntimeError};
use serde::Deserialize;
use serde_json::json;

use crate::_t3_readiness::{Access, Admission, RpcFailure, TIMEOUT, stream_while};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Level {
    None,
    Elevated,
    Severe,
}

/// Storage traffic is left out: work waits on it only for moments.
#[derive(Debug, Deserialize)]
struct Pressure {
    memory: Level,
    cpu: Level,
    disk: Level,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Resources {
    /// Absent until T3 has two samples.
    cpu_utilization: Option<f64>,
    cpu_count: f64,
}

impl Resources {
    fn idle_cores(&self) -> f64 {
        let used = self.cpu_utilization.unwrap_or(1.0).clamp(0.0, 1.0);
        ((1.0 - used) * self.cpu_count).max(0.0)
    }
}

fn unavailable(cause: &'static str) -> RuntimeError {
    RuntimeError::Unavailable {
        cause: NativeCause::Refused { cause },
    }
}

/// Under a token of its own, as a start has: whether work can begin does not
/// hang on the readiness kept in the background.
pub(crate) fn read(access: Access<'_>) -> Result<HostRoom, RuntimeError> {
    let server = access.admit("orchestration:read", "instrukt-room")?;
    let read = pressure(&server).and_then(|pressure| {
        let resources = server.call(
            "server.getHostResources",
            "host resources",
            json!({}),
            TIMEOUT,
            &mut || Ok(()),
        )?;
        Ok((pressure, resources))
    });
    server.finish("t3_room_token_cleanup_failed");
    let (pressure, resources) = read.map_err(|error| error.into_dispatch().into_inner())?;
    let resources: Resources = serde_json::from_value(resources)
        .map_err(|_| unavailable("unrecognized reading of the computer's load"))?;
    let strains = [
        (HostStrain::Processor, pressure.cpu),
        (HostStrain::Memory, pressure.memory),
        (HostStrain::Disk, pressure.disk),
    ];
    Ok(HostRoom {
        strains: strains
            .into_iter()
            .filter(|(_, level)| *level != Level::None)
            .map(|(strain, _)| strain)
            .collect(),
        idle_cores: resources.idle_cores(),
    })
}

/// T3 reports pressure on a subscription only, and its present grade first.
fn pressure(server: &Admission) -> Result<Pressure, RpcFailure> {
    let deadline = Instant::now() + TIMEOUT;
    let seen = std::cell::RefCell::new(None);
    stream_while(
        &server.endpoint,
        server.secret(),
        "subscribeServerConfig",
        &json!({"hostPressure": true, "omitKeybindings": true}),
        &|| seen.borrow().is_none() && Instant::now() < deadline,
        &mut |event| {
            if event["type"] == "hostPressureUpdated" {
                let pressure = Pressure::deserialize(&event["payload"])
                    .map_err(|_| unavailable("unrecognized pressure reading"))?;
                *seen.borrow_mut() = Some(pressure);
            }
            Ok(())
        },
    )?;
    seen.into_inner().ok_or_else(|| {
        RpcFailure::ServerExit(unavailable("the server reports no pressure reading"))
    })
}
