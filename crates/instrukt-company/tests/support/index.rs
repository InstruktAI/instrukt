//! Shared docs-index fixture helper using the production `GlobalIndex` schema version.

use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::index::GlobalIndex;

pub fn write_assistance_index(home: &Home) -> std::io::Result<()> {
    let version = GlobalIndex::default().schema_version;
    fsx::write(
        home.index_file(),
        format!(
            "schema_version: {version}\nsnippets:\n- id: company/procedure/assistance\n  description: Assist.\n  type: procedure\n  scope: global\n  domain: company\n  path: company/procedure/assistance.md\n  source_project: demo\n  role: company-agent\n"
        ),
    )
}
