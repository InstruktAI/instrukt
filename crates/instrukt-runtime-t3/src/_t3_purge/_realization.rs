//! Selection of the evaluated vendor realization for the addressed operation.
use instrukt_runtime::purge::{PurgeUnsupported, RealizationId};
use serde::Deserialize;
use serde_json::Value;

const PIN: &str = include_str!("../../t3.version");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Platform {
    LinuxX64,
    DarwinArm64,
}

// Platform claims are promoted with the pin only after the existing release suite passes.
const QUALIFIED_PLATFORMS: &[Platform] = &[Platform::DarwinArm64];

pub(super) struct Qualified {
    pub id: RealizationId,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Advertised {
    environment_id: String,
    server_version: String,
    orchestration_protocol_version: u64,
    platform: NativePlatform,
}

#[derive(Deserialize)]
struct NativePlatform {
    os: String,
    arch: String,
}

pub(super) fn qualify(value: Value, generation: &str) -> Result<Qualified, PurgeUnsupported> {
    select(value, generation, PIN.trim(), QUALIFIED_PLATFORMS)
}

fn select(
    value: Value,
    generation: &str,
    pin: &str,
    platforms: &[Platform],
) -> Result<Qualified, PurgeUnsupported> {
    let advertised: Advertised = serde_json::from_value(value.clone())
        .map_err(|_| PurgeUnsupported::IncompleteRealization)?;
    if advertised.environment_id.trim().is_empty() || generation.is_empty() {
        return Err(PurgeUnsupported::IncompleteRealization);
    }
    if advertised.server_version != pin {
        return Err(PurgeUnsupported::UnqualifiedRelease);
    }
    if advertised.orchestration_protocol_version != 2 {
        return Err(PurgeUnsupported::IncompatibleNativeSurface);
    }
    let platform = match (
        advertised.platform.os.as_str(),
        advertised.platform.arch.as_str(),
    ) {
        ("linux", "x64") => Platform::LinuxX64,
        ("darwin", "arm64") => Platform::DarwinArm64,
        _ => return Err(PurgeUnsupported::UnqualifiedPlatform),
    };
    if !platforms.contains(&platform) {
        return Err(PurgeUnsupported::UnqualifiedPlatform);
    }
    Ok(Qualified {
        id: RealizationId::new(instrukt_runtime::reference(
            format!("{generation}:{value}").as_bytes(),
        )),
    })
}

#[cfg(test)]
mod tests {
    use instrukt_runtime::purge::PurgeUnsupported;
    use serde_json::json;

    use super::{Platform, select};

    fn descriptor(release: &str) -> serde_json::Value {
        json!({"environmentId":"environment", "serverVersion":release,
            "orchestrationProtocolVersion":2, "platform":{"os":"darwin","arch":"arm64"}})
    }

    #[test]
    fn an_unmatched_release_cannot_acquire_purge_permission() {
        assert!(matches!(
            select(
                descriptor("other"),
                "generation",
                "evaluated",
                &[Platform::DarwinArm64]
            ),
            Err(PurgeUnsupported::UnqualifiedRelease)
        ));
    }

    #[test]
    fn an_unexecuted_platform_cannot_acquire_purge_permission() {
        assert!(matches!(
            select(descriptor("evaluated"), "generation", "evaluated", &[]),
            Err(PurgeUnsupported::UnqualifiedPlatform)
        ));
    }

    #[test]
    fn the_evaluated_release_platform_can_proceed_to_native_checks() {
        assert!(
            select(
                descriptor("evaluated"),
                "generation",
                "evaluated",
                &[Platform::DarwinArm64]
            )
            .is_ok()
        );
    }

    #[test]
    fn missing_authenticated_identity_cannot_acquire_purge_permission() {
        assert!(matches!(
            select(
                json!(null),
                "generation",
                "evaluated",
                &[Platform::DarwinArm64]
            ),
            Err(PurgeUnsupported::IncompleteRealization)
        ));
    }

    #[test]
    fn a_new_connection_generation_invalidates_earlier_permission() {
        let first = select(
            descriptor("evaluated"),
            "first",
            "evaluated",
            &[Platform::DarwinArm64],
        )
        .unwrap();
        let next = select(
            descriptor("evaluated"),
            "next",
            "evaluated",
            &[Platform::DarwinArm64],
        )
        .unwrap();
        assert_ne!(first.id, next.id);
    }
}
