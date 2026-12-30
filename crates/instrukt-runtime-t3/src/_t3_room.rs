//! What T3 says of its computer's room for more work: the pressure it
//! grades itself, over time, and how much of the processor is idle.
use std::sync::Arc;
use std::time::Instant;

use instrukt_core::config::Env;
use instrukt_core::home::Home;
use instrukt_runtime::{
    HostPressure, HostRoom, NativeCause, PressureLevel, PressureReport, PressureWatch, RuntimeError,
};
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::json;

use crate::_t3_readiness::{
    Access, Admission, Issuing, ReadTokenLease, RpcFailure, TIMEOUT, server_endpoint, stream_while,
    stream_while_polling,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Level {
    None,
    Elevated,
    Severe,
}

impl From<Level> for PressureLevel {
    fn from(level: Level) -> Self {
        match level {
            Level::None => Self::None,
            Level::Elevated => Self::Elevated,
            Level::Severe => Self::Severe,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct SevereSince {
    cpu: Option<i64>,
    memory: Option<i64>,
}

/// Storage traffic is left out: work waits on it only for moments.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pressure {
    memory: Level,
    cpu: Level,
    disk: Level,
    #[serde(default)]
    severe_since: Option<SevereSince>,
}

impl Pressure {
    fn into_host_pressure(self) -> HostPressure {
        let processor = PressureLevel::from(self.cpu);
        let memory = PressureLevel::from(self.memory);
        let disk = PressureLevel::from(self.disk);
        let severe_since = self.severe_since.and_then(|since| {
            let cpu_ts = (processor == PressureLevel::Severe)
                .then_some(since.cpu)
                .flatten()
                .and_then(|ms| Timestamp::from_millisecond(ms).ok());
            let mem_ts = (memory == PressureLevel::Severe)
                .then_some(since.memory)
                .flatten()
                .and_then(|ms| Timestamp::from_millisecond(ms).ok());
            match (cpu_ts, mem_ts) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (Some(a), None) | (None, Some(a)) => Some(a),
                (None, None) => None,
            }
        });
        HostPressure {
            processor,
            memory,
            disk,
            severe_since,
        }
    }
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
    let pressure = pressure.into_host_pressure();
    Ok(HostRoom {
        strains: pressure.strains(),
        pressure,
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

/// Standing subscription to T3's `subscribeServerConfig` (`hostPressure: true`),
/// reporting each `hostPressureUpdated` grade change as it arrives under a
/// renewable read-token lease.
pub(crate) struct Watch {
    env: Env,
    lease: Arc<ReadTokenLease>,
}

impl Watch {
    pub(crate) fn new(env: Env, issuing: Issuing) -> Self {
        Self {
            env,
            lease: Arc::new(ReadTokenLease::with_label(
                "instrukt-pressure-watch",
                issuing,
            )),
        }
    }

    fn read(
        &mut self,
        home: &Home,
        report: &mut dyn FnMut(PressureReport),
    ) -> Result<(), RuntimeError> {
        let endpoint = server_endpoint(home, &self.env)?;
        let token = self.lease.get_or_issue(TIMEOUT)?;
        let lease = &self.lease;
        let mut watching_announced = false;
        let outcome = stream_while_polling(
            &endpoint,
            &token.secret,
            "subscribeServerConfig",
            &json!({"hostPressure": true, "omitKeybindings": true}),
            &|| lease.holds(&token.secret),
            &mut |event| match event {
                Some(event) => {
                    if event["type"] == "hostPressureUpdated" {
                        let parsed = Pressure::deserialize(&event["payload"])
                            .map_err(|_| unavailable("unrecognized pressure reading"))?;
                        if !watching_announced {
                            watching_announced = true;
                            report(PressureReport::Watching);
                        }
                        report(PressureReport::Reading(parsed.into_host_pressure()));
                    }
                    Ok(())
                }
                None => {
                    if watching_announced {
                        report(PressureReport::Tick);
                    }
                    Ok(())
                }
            },
        );
        match outcome {
            Ok(()) => Ok(()),
            Err(RpcFailure::Unauthorized(error)) => {
                self.lease.invalidate_if_matching(&token.secret);
                Err(error)
            }
            Err(error) => Err(error.into_dispatch().into_inner()),
        }
    }
}

impl PressureWatch for Watch {
    fn watch(
        &mut self,
        home: &Home,
        report: &mut dyn FnMut(PressureReport),
    ) -> Result<(), RuntimeError> {
        while !self.lease.is_shut_down() {
            if let Err(error) = self.read(home, report)
                && !self.lease.is_shut_down()
            {
                return Err(error);
            }
        }
        Ok(())
    }

    fn stopper(&self) -> Box<dyn Fn() + Send + Sync> {
        let lease = Arc::clone(&self.lease);
        Box::new(move || lease.shutdown())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_runtime::HostStrain;

    #[test]
    fn pressure_parses_graded_levels_and_earliest_compute_severe_since() {
        let raw = json!({
            "memory": "severe",
            "cpu": "severe",
            "io": "severe",
            "disk": "elevated",
            "severeSince": {
                "cpu": 1_798_600_120_000i64,
                "memory": 1_798_600_060_000i64,
                "disk": 1_798_600_000_000i64
            }
        });
        let pressure = Pressure::deserialize(&raw).unwrap().into_host_pressure();
        assert_eq!(pressure.processor, PressureLevel::Severe);
        assert_eq!(pressure.memory, PressureLevel::Severe);
        assert_eq!(pressure.disk, PressureLevel::Elevated);
        assert_eq!(
            pressure.strains(),
            vec![HostStrain::Processor, HostStrain::Memory, HostStrain::Disk]
        );
        assert_eq!(
            pressure.severe_compute_strains(),
            vec![HostStrain::Processor, HostStrain::Memory]
        );
        assert_eq!(
            pressure.severe_since,
            Some(Timestamp::from_millisecond(1_798_600_060_000).unwrap())
        );
    }

    #[test]
    fn pressure_ignores_disk_severe_since_and_handles_missing_field() {
        let raw = json!({
            "memory": "none",
            "cpu": "elevated",
            "disk": "severe",
            "severeSince": {
                "cpu": 1_798_600_120_000i64,
                "disk": 1_798_600_000_000i64
            }
        });
        let pressure = Pressure::deserialize(&raw).unwrap().into_host_pressure();
        assert!(pressure.severe_compute_strains().is_empty());
        assert_eq!(pressure.severe_since, None);
        assert!(!pressure.compute_calm());

        let legacy = json!({"memory": "none", "cpu": "none", "disk": "none"});
        let pressure = Pressure::deserialize(&legacy).unwrap().into_host_pressure();
        assert!(pressure.compute_calm());
        assert_eq!(pressure.severe_since, None);
    }
}
