//! Pre-transaction publication gates for compressed-unit currency and runtime
//! entrypoint byte caps (`project/instrukt/spec/feature/publication/compressed-units`).

use std::collections::BTreeMap;

use super::super::_agents::DESTINATIONS;
use super::super::_render::{GlobalFile, Renderer, global_file_text};
use super::super::_source::Committed;
use super::super::_units::{self, UnitsOutcome, UnitsReport};
use super::super::{BudgetEntry, PublicationError};
use super::Refusal;
use crate::docs::Lens;
use crate::home::Home;

/// Inspects the committed tree's compressed units under `Lens::Current`,
/// returning `Some(Refusal::Units(report))` whenever any in-scope unit is
/// stale, missing, orphaned, or carries a finding.
pub(in crate::publication) fn check_units(
    committed: &Committed,
) -> Result<Option<Refusal>, PublicationError> {
    let report = _units::inspect(committed, Lens::Current)?;
    Ok((report.outcome() != UnitsOutcome::NothingToCompress).then_some(Refusal::Units(report)))
}

/// Renders and checks every capped destination in `DESTINATIONS` against its
/// declared `max_bytes` before any write transaction begins, reusing the
/// rendered global files for configured targets.
///
/// Checking all capped destinations regardless of whether each runtime is
/// locally installed guarantees that over-cap `docs/system/` never publishes
/// silently in CI or on machines lacking that runtime.
pub(in crate::publication) fn check_global_budgets(
    home: &Home,
    renderer: &Renderer<'_>,
) -> Result<Result<BTreeMap<String, GlobalFile>, Refusal>, PublicationError> {
    let mut cached = BTreeMap::new();
    let mut over = Vec::new();
    for destination in DESTINATIONS.iter().filter(|dest| dest.max_bytes.is_some()) {
        let Some(cap) = destination.max_bytes else {
            continue;
        };
        let global = match renderer.global_file(destination.cli) {
            Ok(global) => global,
            Err(PublicationError::UnitFindings { findings }) => {
                return Ok(Err(Refusal::Units(UnitsReport {
                    findings,
                    ..UnitsReport::default()
                })));
            }
            Err(error) => return Err(error),
        };
        let copy = home
            .rendered_dir()
            .join(format!("{}.uncompressed.md", destination.cli));
        let text = global_file_text(
            destination.cli,
            &global.text,
            global.units.then_some(copy.as_path()),
        )?;
        if text.len() > cap {
            over.push(BudgetEntry {
                runtime: destination.cli.to_owned(),
                bytes: text.len(),
                cap,
            });
        }
        cached.insert(destination.cli.to_owned(), global);
    }
    if !over.is_empty() {
        return Ok(Err(Refusal::BudgetOverrun(over)));
    }
    Ok(Ok(cached))
}
